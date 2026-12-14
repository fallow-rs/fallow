//! The cache borrows strings and fact groups on write. Each read decodes
//! owned buffers and moves them into the module. The graph and the cache
//! share immutable slices through `Arc`.

use std::cell::RefCell;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use bitcode::{Decode, Encode};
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

// The encoder for a box accepts any pointer that dereferences to the same
// type. This view gives bitcode that pointer without a second allocation.
struct Borrowed<'a, T>(&'a T);

impl<T> std::ops::Deref for Borrowed<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        self.0
    }
}

impl<T: Encode> Encode for Borrowed<'_, T> {
    type Encoder = <Box<T> as Encode>::Encoder;
}

// Keep the field order identical for the borrowed writer and the owned reader.
// Rows with spans use the same schema with either borrowed or owned strings.
macro_rules! payload {
    ($view:ident, $owned:ident,
        rows { $($row:ident: $record:ident),* $(,)? }
        scalars { $($scalar:ident: $value:ty),* $(,)? }
        facts { $($field:ident: $ty:ty),* $(,)? }
    ) => {
        #[derive(Encode)]
        struct $view<'a> {
            $($row: Vec<$record<&'a str>>,)*
            $($scalar: $value,)*
            $($field: Borrowed<'a, $ty>,)*
        }

        #[derive(Decode)]
        pub(super) struct $owned {
            $(pub(super) $row: Vec<$record>,)*
            $($scalar: $value,)*
            $($field: $ty,)*
        }
    };
}

payload!(
    PayloadView, Payload,
    rows {
        exports: CachedExport,
        imports: CachedImport,
        re_exports: CachedReExport,
        dynamic_imports: CachedDynamicImport,
        dynamic_import_patterns: CachedDynamicImportPattern,
        require_calls: CachedRequireCall,
        suppressions: CachedSuppression,
        unknown_suppression_kinds: CachedUnknownSuppressionKind,
        range_marker_problems: CachedRangeMarkerProblem,
        inline_thresholds: CachedInlineThreshold,
        inline_threshold_problems: CachedInlineThresholdProblem,
        local_type_declarations: CachedLocalTypeDeclaration,
        public_signature_type_references: CachedPublicSignatureTypeReference,
        namespace_object_aliases: CachedNamespaceObjectAlias,
    }
    scalars {
        has_cjs_exports: bool,
        has_angular_component_template_url: bool,
        parse_error_count: u32,
        parse_panicked: bool,
        parse_nesting_too_deep: bool,
        has_global_declarations: bool,
        jsx_runtime_from_config: bool,
    }
    facts {
        unused_import_bindings: Vec<String>,
        type_referenced_import_bindings: Vec<String>,
        value_referenced_import_bindings: Vec<String>,
        class_heritage: Vec<fallow_types::extract::ClassHeritageInfo>,
        callee_uses: Vec<fallow_types::extract::CalleeUse>,
        proof_facts: Option<Box<fallow_types::extract::ProofFacts>>,
        triple_slash_reference_paths: Box<[String]>,
        effect_facts: Option<Box<fallow_types::extract::EffectFacts>>,
        boundary_facts: Option<Box<fallow_types::extract::BoundaryFacts>>,
        angular_facts: Option<Box<fallow_types::extract::AngularFacts>>,
        sfc_facts: Option<Box<fallow_types::extract::SfcComponentFacts>>,
        template_facts: Option<Box<fallow_types::extract::TemplateFacts>>,
        loader_facts: Option<Box<fallow_types::extract::RouteLoaderFacts>>,
        react_facts: Option<Box<fallow_types::extract::ReactFacts>>,
        resolver_facts: Option<Box<fallow_types::extract::ResolverExtras>>,
        package_facts: Option<Box<fallow_types::extract::PackageFacts>>,
    }
);

payload!(
    FlagView, FlagPayload,
    rows {}
    scalars {}
    facts {
        uses: Vec<fallow_types::extract::FlagUse>,
        registry: Option<Box<fallow_types::extract::FlagRegistryFacts>>,
    }
);

fn cached_exports_to_module(exports: Vec<CachedExport>) -> Vec<crate::ExportInfo> {
    exports
        .into_iter()
        .map(|export| crate::ExportInfo {
            name: if export.is_default {
                ExportName::Default
            } else {
                ExportName::Named(export.name)
            },
            local_name: export.local_name,
            is_type_only: export.is_type_only,
            is_side_effect_used: export.is_side_effect_used,
            visibility: visibility_from_cached(export.visibility),
            expected_unused_reason: export.expected_unused_reason,
            deprecated: export.deprecated,
            deprecated_reason: export.deprecated_reason.map(String::into_boxed_str),
            span: Span::new(export.span_start, export.span_end),
            members: export
                .members
                .into_iter()
                .map(|member| crate::MemberInfo {
                    name: member.name,
                    kind: member.kind,
                    span: Span::new(member.span_start, member.span_end),
                    has_decorator: member.has_decorator,
                    decorator_names: member.decorator_names,
                    is_instance_returning_static: member.is_instance_returning_static,
                    is_self_returning: member.is_self_returning,
                    override_base: member.override_base,
                    is_protected: member.is_protected,
                    is_static: member.is_static,
                    pairs_with_symbol_dispose: member.pairs_with_symbol_dispose,
                })
                .collect(),
            super_class: export.super_class,
        })
        .collect()
}

fn cached_to_imported_name(kind: u8, name: String) -> crate::ImportedName {
    match kind {
        IMPORT_KIND_DEFAULT => crate::ImportedName::Default,
        IMPORT_KIND_NAMESPACE => crate::ImportedName::Namespace,
        IMPORT_KIND_SIDE_EFFECT => crate::ImportedName::SideEffect,
        _ => crate::ImportedName::Named(name),
    }
}

fn imported_name_to_cached(imported_name: &crate::ImportedName) -> (u8, &str) {
    match imported_name {
        crate::ImportedName::Named(name) => (IMPORT_KIND_NAMED, name.as_str()),
        crate::ImportedName::Default => (IMPORT_KIND_DEFAULT, ""),
        crate::ImportedName::Namespace => (IMPORT_KIND_NAMESPACE, ""),
        crate::ImportedName::SideEffect => (IMPORT_KIND_SIDE_EFFECT, ""),
    }
}

fn cached_imports_to_module(imports: Vec<CachedImport>) -> Vec<crate::ImportInfo> {
    imports
        .into_iter()
        .map(|import| crate::ImportInfo {
            source: import.source,
            imported_name: cached_to_imported_name(import.kind, import.imported_name),
            local_name: import.local_name,
            is_type_only: import.is_type_only,
            is_type_only_star: import.is_type_only_star,
            from_style: import.from_style,
            span: Span::new(import.span_start, import.span_end),
            source_span: Span::new(import.source_span_start, import.source_span_end),
            statement_span: Span::new(import.statement_span_start, import.statement_span_end),
        })
        .collect()
}

fn cached_re_exports_to_module(re_exports: Vec<CachedReExport>) -> Vec<crate::ReExportInfo> {
    re_exports
        .into_iter()
        .map(|re_export| crate::ReExportInfo {
            source: re_export.source,
            imported_name: re_export.imported_name,
            exported_name: re_export.exported_name,
            is_type_only: re_export.is_type_only,
            span: Span::new(re_export.span_start, re_export.span_end),
            statement_span: Span::new(re_export.statement_span_start, re_export.statement_span_end),
            source_span: Span::new(re_export.source_span_start, re_export.source_span_end),
            visibility: visibility_from_cached(re_export.visibility),
            expected_unused_reason: re_export.expected_unused_reason,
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
    dynamic_imports: Vec<CachedDynamicImport>,
) -> Vec<crate::DynamicImportInfo> {
    dynamic_imports
        .into_iter()
        .map(|dynamic_import| crate::DynamicImportInfo {
            source: dynamic_import.source,
            span: Span::new(dynamic_import.span_start, dynamic_import.span_end),
            destructured_names: dynamic_import.destructured_names,
            destructured_locals: dynamic_import.destructured_locals,
            local_name: dynamic_import.local_name,
            is_speculative: dynamic_import.is_speculative,
            value_escapes: dynamic_import.value_escapes,
        })
        .collect()
}

fn cached_require_calls_to_module(
    require_calls: Vec<CachedRequireCall>,
) -> Vec<crate::RequireCallInfo> {
    require_calls
        .into_iter()
        .map(|require_call| crate::RequireCallInfo {
            source: require_call.source,
            span: Span::new(require_call.span_start, require_call.span_end),
            source_span: Span::new(require_call.source_span_start, require_call.source_span_end),
            destructured_names: require_call.destructured_names,
            destructured_locals: require_call.destructured_locals,
            local_name: require_call.local_name,
            is_type_only: require_call.is_type_only,
        })
        .collect()
}

fn cached_dynamic_patterns_to_module(
    dynamic_import_patterns: Vec<CachedDynamicImportPattern>,
) -> Vec<crate::DynamicImportPattern> {
    dynamic_import_patterns
        .into_iter()
        .map(|pattern| crate::DynamicImportPattern {
            prefix: pattern.prefix,
            suffix: pattern.suffix,
            excludes: pattern.excludes,
            span: Span::new(pattern.span_start, pattern.span_end),
            mechanism: pattern.mechanism,
            imported_name: cached_to_imported_name(pattern.import_kind, pattern.imported_name),
        })
        .collect()
}

fn cached_suppressions_to_module(
    suppressions: Vec<CachedSuppression>,
) -> Vec<crate::suppress::Suppression> {
    suppressions
        .into_iter()
        .map(|suppression| {
            let target = if suppression.kind == 0 {
                None
            } else if suppression.kind
                == crate::suppress::IssueKind::PolicyViolation.to_discriminant()
                && !suppression.policy_pack.is_empty()
                && !suppression.policy_rule_id.is_empty()
            {
                Some(SuppressionTarget::PolicyRule(PolicyRuleSuppression::new(
                    suppression.policy_pack,
                    suppression.policy_rule_id,
                )))
            } else {
                crate::suppress::IssueKind::from_discriminant(suppression.kind)
                    .map(SuppressionTarget::Issue)
            };
            crate::suppress::Suppression {
                line: suppression.line,
                comment_line: suppression.comment_line,
                target,
                reason: suppression.reason,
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
    problems: Vec<CachedRangeMarkerProblem>,
) -> Vec<fallow_types::suppress::RangeMarkerProblem> {
    problems
        .into_iter()
        .filter_map(|problem| {
            Some(fallow_types::suppress::RangeMarkerProblem {
                line: problem.line,
                kind: fallow_types::suppress::RangeMarkerProblemKind::from_code(problem.kind)?,
                token: problem.token,
            })
        })
        .collect()
}

fn module_range_problems_to_cached(
    problems: &[fallow_types::suppress::RangeMarkerProblem],
) -> Vec<CachedRangeMarkerProblem<&str>> {
    problems
        .iter()
        .map(|problem| CachedRangeMarkerProblem {
            line: problem.line,
            kind: problem.kind.to_code(),
            token: problem.token.as_deref(),
        })
        .collect()
}

fn cached_inline_thresholds_to_module(
    inline_thresholds: Vec<CachedInlineThreshold>,
    inline_threshold_problems: Vec<CachedInlineThresholdProblem>,
) -> fallow_types::inline_threshold::InlineThresholdOverrides {
    use fallow_types::inline_threshold::{
        InlineThresholdOverride, InlineThresholdProblem, InlineThresholdProblemKind,
    };
    fallow_types::inline_threshold::InlineThresholdOverrides {
        entries: inline_thresholds
            .into_iter()
            .map(|entry| InlineThresholdOverride {
                line: entry.line,
                comment_line: entry.comment_line,
                max_cyclomatic: entry.max_cyclomatic,
                max_cognitive: entry.max_cognitive,
                max_crap: entry.max_crap,
                max_unit_size: entry.max_unit_size,
                reason: entry.reason,
            })
            .collect(),
        problems: inline_threshold_problems
            .into_iter()
            .filter_map(|problem| {
                Some(InlineThresholdProblem {
                    line: problem.line,
                    kind: InlineThresholdProblemKind::from_code(problem.kind)?,
                    token: problem.token,
                })
            })
            .collect(),
    }
}

fn cached_unknown_suppressions_to_module(
    unknown_suppression_kinds: Vec<CachedUnknownSuppressionKind>,
) -> Vec<fallow_types::suppress::UnknownSuppressionKind> {
    unknown_suppression_kinds
        .into_iter()
        .map(|unknown| fallow_types::suppress::UnknownSuppressionKind {
            comment_line: unknown.comment_line,
            is_file_level: unknown.is_file_level,
            token: unknown.token,
            reason: unknown.reason,
        })
        .collect()
}

fn cached_local_types_to_module(
    local_type_declarations: Vec<CachedLocalTypeDeclaration>,
) -> Vec<crate::LocalTypeDeclaration> {
    local_type_declarations
        .into_iter()
        .map(|declaration| crate::LocalTypeDeclaration {
            name: declaration.name,
            span: Span::new(declaration.span_start, declaration.span_end),
        })
        .collect()
}

fn cached_signature_refs_to_module(
    public_signature_type_references: Vec<CachedPublicSignatureTypeReference>,
) -> Vec<crate::PublicSignatureTypeReference> {
    public_signature_type_references
        .into_iter()
        .map(|reference| crate::PublicSignatureTypeReference {
            export_name: reference.export_name,
            type_name: reference.type_name,
            span: Span::new(reference.span_start, reference.span_end),
            from_satisfies: reference.from_satisfies,
        })
        .collect()
}

fn cached_namespace_aliases_to_module(
    namespace_object_aliases: Vec<CachedNamespaceObjectAlias>,
) -> Vec<NamespaceObjectAlias> {
    namespace_object_aliases
        .into_iter()
        .map(|alias| NamespaceObjectAlias {
            via_export_name: alias.via_export_name,
            suffix: alias.suffix,
            namespace_local: alias.namespace_local,
        })
        .collect()
}

fn module_exports_to_cached(exports: &[crate::ExportInfo]) -> Vec<CachedExport<&str>> {
    exports
        .iter()
        .map(|export| CachedExport {
            name: match &export.name {
                ExportName::Named(name) => name.as_str(),
                ExportName::Default => "",
            },
            is_default: matches!(export.name, ExportName::Default),
            is_type_only: export.is_type_only,
            is_side_effect_used: export.is_side_effect_used,
            visibility: export.visibility as u8,
            expected_unused_reason: export.expected_unused_reason.as_deref(),
            deprecated: export.deprecated,
            deprecated_reason: export.deprecated_reason.as_deref(),
            local_name: export.local_name.as_deref(),
            span_start: export.span.start,
            span_end: export.span.end,
            members: export
                .members
                .iter()
                .map(|member| CachedMember {
                    name: member.name.as_str(),
                    kind: member.kind,
                    span_start: member.span.start,
                    span_end: member.span.end,
                    has_decorator: member.has_decorator,
                    decorator_names: member.decorator_names.iter().map(String::as_str).collect(),
                    is_instance_returning_static: member.is_instance_returning_static,
                    is_self_returning: member.is_self_returning,
                    override_base: member.override_base.as_deref(),
                    is_protected: member.is_protected,
                    is_static: member.is_static,
                    pairs_with_symbol_dispose: member.pairs_with_symbol_dispose,
                })
                .collect(),
            super_class: export.super_class.as_deref(),
        })
        .collect()
}

fn module_imports_to_cached(imports: &[crate::ImportInfo]) -> Vec<CachedImport<&str>> {
    imports
        .iter()
        .map(|import| {
            let (kind, imported_name) = imported_name_to_cached(&import.imported_name);
            CachedImport {
                source: import.source.as_str(),
                imported_name,
                local_name: import.local_name.as_str(),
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

fn module_re_exports_to_cached(re_exports: &[crate::ReExportInfo]) -> Vec<CachedReExport<&str>> {
    re_exports
        .iter()
        .map(|re_export| CachedReExport {
            source: re_export.source.as_str(),
            imported_name: re_export.imported_name.as_str(),
            exported_name: re_export.exported_name.as_str(),
            is_type_only: re_export.is_type_only,
            span_start: re_export.span.start,
            span_end: re_export.span.end,
            statement_span_start: re_export.statement_span.start,
            statement_span_end: re_export.statement_span.end,
            source_span_start: re_export.source_span.start,
            source_span_end: re_export.source_span.end,
            visibility: re_export.visibility as u8,
            expected_unused_reason: re_export.expected_unused_reason.as_deref(),
        })
        .collect()
}

fn module_dynamic_imports_to_cached(
    dynamic_imports: &[crate::DynamicImportInfo],
) -> Vec<CachedDynamicImport<&str>> {
    dynamic_imports
        .iter()
        .map(|dynamic_import| CachedDynamicImport {
            source: dynamic_import.source.as_str(),
            span_start: dynamic_import.span.start,
            span_end: dynamic_import.span.end,
            destructured_names: dynamic_import
                .destructured_names
                .iter()
                .map(String::as_str)
                .collect(),
            destructured_locals: dynamic_import
                .destructured_locals
                .iter()
                .map(|(name, local)| (name.as_str(), local.as_str()))
                .collect(),
            local_name: dynamic_import.local_name.as_deref(),
            is_speculative: dynamic_import.is_speculative,
            value_escapes: dynamic_import.value_escapes,
        })
        .collect()
}

fn module_require_calls_to_cached(
    require_calls: &[crate::RequireCallInfo],
) -> Vec<CachedRequireCall<&str>> {
    require_calls
        .iter()
        .map(|require_call| CachedRequireCall {
            source: require_call.source.as_str(),
            span_start: require_call.span.start,
            span_end: require_call.span.end,
            source_span_start: require_call.source_span.start,
            source_span_end: require_call.source_span.end,
            destructured_names: require_call
                .destructured_names
                .iter()
                .map(String::as_str)
                .collect(),
            destructured_locals: require_call
                .destructured_locals
                .iter()
                .map(|(name, local)| (name.as_str(), local.as_str()))
                .collect(),
            local_name: require_call.local_name.as_deref(),
            is_type_only: require_call.is_type_only,
        })
        .collect()
}

fn module_dynamic_patterns_to_cached(
    dynamic_import_patterns: &[crate::DynamicImportPattern],
) -> Vec<CachedDynamicImportPattern<&str>> {
    dynamic_import_patterns
        .iter()
        .map(|pattern| {
            let (import_kind, imported_name) = imported_name_to_cached(&pattern.imported_name);
            CachedDynamicImportPattern {
                prefix: pattern.prefix.as_str(),
                suffix: pattern.suffix.as_deref(),
                excludes: pattern.excludes.iter().map(String::as_str).collect(),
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
) -> Vec<CachedSuppression<&str>> {
    suppressions
        .iter()
        .map(|suppression| {
            let (kind, policy_pack, policy_rule_id) = match &suppression.target {
                None => (0, "", ""),
                Some(SuppressionTarget::Issue(kind)) => (kind.to_discriminant(), "", ""),
                Some(SuppressionTarget::PolicyRule(target)) => (
                    crate::suppress::IssueKind::PolicyViolation.to_discriminant(),
                    target.pack.as_str(),
                    target.rule_id.as_str(),
                ),
            };
            CachedSuppression {
                line: suppression.line,
                comment_line: suppression.comment_line,
                kind,
                policy_pack,
                policy_rule_id,
                reason: suppression.reason.as_deref(),
                range_end_line: suppression.range_end_line().unwrap_or(0),
            }
        })
        .collect()
}

fn module_unknown_suppressions_to_cached(
    unknown_suppression_kinds: &[fallow_types::suppress::UnknownSuppressionKind],
) -> Vec<CachedUnknownSuppressionKind<&str>> {
    unknown_suppression_kinds
        .iter()
        .map(|unknown| CachedUnknownSuppressionKind {
            comment_line: unknown.comment_line,
            is_file_level: unknown.is_file_level,
            token: unknown.token.as_str(),
            reason: unknown.reason.as_deref(),
        })
        .collect()
}

fn module_local_types_to_cached(
    local_type_declarations: &[crate::LocalTypeDeclaration],
) -> Vec<CachedLocalTypeDeclaration<&str>> {
    local_type_declarations
        .iter()
        .map(|declaration| CachedLocalTypeDeclaration {
            name: declaration.name.as_str(),
            span_start: declaration.span.start,
            span_end: declaration.span.end,
        })
        .collect()
}

fn module_signature_refs_to_cached(
    public_signature_type_references: &[crate::PublicSignatureTypeReference],
) -> Vec<CachedPublicSignatureTypeReference<&str>> {
    public_signature_type_references
        .iter()
        .map(|reference| CachedPublicSignatureTypeReference {
            export_name: reference.export_name.as_str(),
            type_name: reference.type_name.as_str(),
            span_start: reference.span.start,
            span_end: reference.span.end,
            from_satisfies: reference.from_satisfies,
        })
        .collect()
}

fn module_namespace_aliases_to_cached(
    namespace_object_aliases: &[NamespaceObjectAlias],
) -> Vec<CachedNamespaceObjectAlias<&str>> {
    namespace_object_aliases
        .iter()
        .map(|alias| CachedNamespaceObjectAlias {
            via_export_name: alias.via_export_name.as_str(),
            suffix: alias.suffix.as_str(),
            namespace_local: alias.namespace_local.as_str(),
        })
        .collect()
}

// A separate buffer per worker reuses the encoders and decoders of nested
// rows. No borrow of a buffer escapes a cache operation.
thread_local! {
    static CODEC: RefCell<bitcode::Buffer> = RefCell::new(bitcode::Buffer::new());
}

fn encode<T: Encode>(value: &T) -> Box<[u8]> {
    CODEC.with_borrow_mut(|codec| Box::from(codec.encode(value)))
}

fn decode<T: bitcode::DecodeOwned>(bytes: &[u8]) -> Result<T, bitcode::Error> {
    CODEC.with_borrow_mut(|codec| codec.decode(bytes))
}

fn share_nonempty<T>(slice: &Arc<[T]>) -> Option<Arc<[T]>> {
    (!slice.is_empty()).then(|| Arc::clone(slice))
}

fn shared_or_empty<T>(slice: Option<&Arc<[T]>>) -> Arc<[T]> {
    slice.map(Arc::clone).unwrap_or_default()
}

/// Restore an entry for a caller that can accept missing optional facts.
#[must_use]
pub fn cached_to_module_opts(
    cached: &CachedModule,
    file_id: fallow_types::discover::FileId,
    need_complexity: bool,
    need_call_facts: bool,
) -> crate::ModuleInfo {
    let needs = crate::ParseNeeds {
        complexity: need_complexity,
        call_facts: false,
        ..crate::ParseNeeds::ALL
    };
    let mut module =
        restore(cached, file_id, needs).unwrap_or_else(|_| crate::ModuleInfo::empty(file_id));
    if need_call_facts {
        module.function_contracts =
            decode_optional(cached.call_facts.as_deref()).unwrap_or_default();
    }
    module
}

/// Restore a cache hit. The parser must supply missing or unreadable facts.
#[must_use]
pub fn cached_hit_to_module(
    cached: &CachedModule,
    file_id: fallow_types::discover::FileId,
    needs: crate::ParseNeeds,
) -> Option<crate::ModuleInfo> {
    if !cached.extracted().covers(needs) {
        return None;
    }
    restore(cached, file_id, needs).map_err(|error| {
        cached.rejected.get_or_init(|| ());
        tracing::warn!(%error, "Cannot decode cached module facts. Fallow will parse the file again.");
    }).ok()
}

fn decode_optional<T: bitcode::DecodeOwned>(
    blob: Option<&[u8]>,
) -> Result<Option<T>, bitcode::Error> {
    blob.filter(|bytes| !bytes.is_empty())
        .map(decode)
        .transpose()
}

fn restore(
    cached: &CachedModule,
    file_id: fallow_types::discover::FileId,
    needs: crate::ParseNeeds,
) -> Result<crate::ModuleInfo, bitcode::Error> {
    let payload: Payload = decode(&cached.payload)?;
    let (flag_uses, flag_registry_facts) = decode_optional::<FlagPayload>(cached.flags.as_deref())?
        .map(|flags| (flags.uses, flags.registry))
        .unwrap_or_default();
    Ok(crate::ModuleInfo {
        file_id,
        content_hash: cached.content_hash,
        exports: cached_exports_to_module(payload.exports).into(),
        imports: cached_imports_to_module(payload.imports),
        re_exports: cached_re_exports_to_module(payload.re_exports),
        dynamic_imports: cached_dynamic_imports_to_module(payload.dynamic_imports),
        dynamic_import_patterns: cached_dynamic_patterns_to_module(payload.dynamic_import_patterns),
        require_calls: cached_require_calls_to_module(payload.require_calls),
        suppressions: cached_suppressions_to_module(payload.suppressions),
        suppression_extras: fallow_types::extract::SuppressionExtras {
            unknown_suppression_kinds: cached_unknown_suppressions_to_module(
                payload.unknown_suppression_kinds,
            ),
            range_marker_problems: cached_range_problems_to_module(payload.range_marker_problems),
            inline_threshold_overrides: cached_inline_thresholds_to_module(
                payload.inline_thresholds,
                payload.inline_threshold_problems,
            ),
        }
        .into_option(),
        local_type_declarations: cached_local_types_to_module(payload.local_type_declarations),
        public_signature_type_references: cached_signature_refs_to_module(
            payload.public_signature_type_references,
        ),
        namespace_object_aliases: cached_namespace_aliases_to_module(
            payload.namespace_object_aliases,
        ),
        referenced_import_bindings: Vec::new(),
        flag_uses,
        flag_registry_facts,
        complexity: if needs.complexity {
            decode_optional(cached.complexity.as_deref())?.unwrap_or_default()
        } else {
            Vec::new()
        },
        security_facts: if needs.security {
            decode_optional(cached.security.as_deref())?
        } else {
            None
        },
        component_contracts: decode_optional(cached.component_contracts.as_deref())?,
        function_contracts: if needs.call_facts {
            decode_optional(cached.call_facts.as_deref())?
        } else {
            None
        },
        has_cjs_exports: payload.has_cjs_exports,
        has_angular_component_template_url: payload.has_angular_component_template_url,
        parse_error_count: payload.parse_error_count,
        parse_panicked: payload.parse_panicked,
        parse_nesting_too_deep: payload.parse_nesting_too_deep,
        unused_import_bindings: payload.unused_import_bindings,
        type_referenced_import_bindings: payload.type_referenced_import_bindings,
        value_referenced_import_bindings: payload.value_referenced_import_bindings,
        class_heritage: payload.class_heritage,
        callee_uses: payload.callee_uses,
        proof_facts: payload.proof_facts,
        has_global_declarations: payload.has_global_declarations,
        triple_slash_reference_paths: payload.triple_slash_reference_paths,
        effect_facts: payload.effect_facts,
        boundary_facts: payload.boundary_facts,
        angular_facts: payload.angular_facts,
        sfc_facts: payload.sfc_facts,
        template_facts: payload.template_facts,
        loader_facts: payload.loader_facts,
        react_facts: payload.react_facts,
        resolver_facts: payload.resolver_facts,
        package_facts: payload.package_facts,
        module_flags: fallow_types::extract::ModuleFlags::from_script(
            payload.jsx_runtime_from_config,
        ),
        line_offsets: Arc::clone(&cached.line_offsets),
        member_accesses: Arc::clone(&cached.member_accesses),
        semantic_facts: shared_or_empty(cached.semantic_facts.as_ref()),
        whole_object_uses: Arc::clone(&cached.whole_object_uses),
        exported_factory_returns: shared_or_empty(cached.exported_factory_returns.as_ref()),
        exported_factory_return_object_shapes: shared_or_empty(
            cached.exported_factory_return_object_shapes.as_ref(),
        ),
        type_member_types: shared_or_empty(cached.type_member_types.as_ref()),
        imported_call_sites: Arc::clone(&cached.imported_call_sites),
        import_binding_references: Arc::clone(&cached.import_binding_references),
    })
}

fn encode_block<T: Encode>(facts: Option<&T>) -> Box<[u8]> {
    facts.map_or_else(Box::default, encode)
}

/// Encode a module for the store. A skipped pass has no block. An empty
/// block records a completed pass that found no facts.
#[must_use]
pub fn module_to_cached(
    module: &crate::ModuleInfo,
    fingerprint: fallow_types::source_fingerprint::SourceFingerprint,
    extracted: crate::ParseNeeds,
) -> CachedModule {
    let flags = FlagView {
        uses: Borrowed(&module.flag_uses),
        registry: Borrowed(&module.flag_registry_facts),
    };
    CachedModule {
        content_hash: module.content_hash,
        mtime_ns: fingerprint.mtime_ns,
        ctime_ns: fingerprint.ctime_ns,
        file_size: fingerprint.file_size,
        last_seen_secs: current_unix_seconds(),
        rejected: std::sync::OnceLock::new(),
        payload: encode(&payload_view(module)),
        complexity: extracted
            .complexity
            .then(|| encode_block((!module.complexity.is_empty()).then_some(&module.complexity))),
        flags: extracted.flags.then(|| {
            encode_block(
                (!module.flag_uses.is_empty() || module.flag_registry_facts.is_some())
                    .then_some(&flags),
            )
        }),
        call_facts: extracted
            .call_facts
            .then(|| encode_block(module.function_contracts.as_deref())),
        security: extracted
            .security
            .then(|| encode_block(module.security_facts.as_deref())),
        component_contracts: extracted
            .component_contracts
            .then(|| encode_block(module.component_contracts.as_deref())),
        line_offsets: Arc::clone(&module.line_offsets),
        member_accesses: Arc::clone(&module.member_accesses),
        semantic_facts: share_nonempty(&module.semantic_facts),
        whole_object_uses: Arc::clone(&module.whole_object_uses),
        exported_factory_returns: share_nonempty(&module.exported_factory_returns),
        exported_factory_return_object_shapes: share_nonempty(
            &module.exported_factory_return_object_shapes,
        ),
        type_member_types: share_nonempty(&module.type_member_types),
        imported_call_sites: Arc::clone(&module.imported_call_sites),
        import_binding_references: Arc::clone(&module.import_binding_references),
    }
}

fn payload_view(module: &crate::ModuleInfo) -> PayloadView<'_> {
    PayloadView {
        exports: module_exports_to_cached(&module.exports),
        imports: module_imports_to_cached(&module.imports),
        re_exports: module_re_exports_to_cached(&module.re_exports),
        dynamic_imports: module_dynamic_imports_to_cached(&module.dynamic_imports),
        dynamic_import_patterns: module_dynamic_patterns_to_cached(&module.dynamic_import_patterns),
        require_calls: module_require_calls_to_cached(&module.require_calls),
        suppressions: module_suppressions_to_cached(&module.suppressions),
        unknown_suppression_kinds: module_unknown_suppressions_to_cached(
            module.unknown_suppression_kinds(),
        ),
        range_marker_problems: module_range_problems_to_cached(module.range_marker_problems()),
        local_type_declarations: module_local_types_to_cached(&module.local_type_declarations),
        public_signature_type_references: module_signature_refs_to_cached(
            &module.public_signature_type_references,
        ),
        namespace_object_aliases: module_namespace_aliases_to_cached(
            &module.namespace_object_aliases,
        ),
        inline_thresholds: module
            .inline_threshold_overrides()
            .entries
            .iter()
            .map(|entry| CachedInlineThreshold {
                line: entry.line,
                comment_line: entry.comment_line,
                max_cyclomatic: entry.max_cyclomatic,
                max_cognitive: entry.max_cognitive,
                max_crap: entry.max_crap,
                max_unit_size: entry.max_unit_size,
                reason: entry.reason.as_str(),
            })
            .collect(),
        inline_threshold_problems: module
            .inline_threshold_overrides()
            .problems
            .iter()
            .map(|problem| CachedInlineThresholdProblem {
                line: problem.line,
                kind: problem.kind.to_code(),
                token: problem.token.as_deref(),
            })
            .collect(),
        has_cjs_exports: module.has_cjs_exports,
        has_angular_component_template_url: module.has_angular_component_template_url,
        parse_error_count: module.parse_error_count,
        parse_panicked: module.parse_panicked,
        parse_nesting_too_deep: module.parse_nesting_too_deep,
        unused_import_bindings: Borrowed(&module.unused_import_bindings),
        type_referenced_import_bindings: Borrowed(&module.type_referenced_import_bindings),
        value_referenced_import_bindings: Borrowed(&module.value_referenced_import_bindings),
        class_heritage: Borrowed(&module.class_heritage),
        callee_uses: Borrowed(&module.callee_uses),
        proof_facts: Borrowed(&module.proof_facts),
        has_global_declarations: module.has_global_declarations,
        triple_slash_reference_paths: Borrowed(&module.triple_slash_reference_paths),
        effect_facts: Borrowed(&module.effect_facts),
        boundary_facts: Borrowed(&module.boundary_facts),
        angular_facts: Borrowed(&module.angular_facts),
        sfc_facts: Borrowed(&module.sfc_facts),
        template_facts: Borrowed(&module.template_facts),
        loader_facts: Borrowed(&module.loader_facts),
        react_facts: Borrowed(&module.react_facts),
        resolver_facts: Borrowed(&module.resolver_facts),
        package_facts: Borrowed(&module.package_facts),
        jsx_runtime_from_config: module.jsx_runtime_from_config(),
    }
}

/// Build a cache entry from literal timestamps for tests.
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
