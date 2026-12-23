//! The cache keeps native rows in memory. Only the store converts spans
//! and enum values to their on-disk representation.

use bitcode::{Decode, Encode};
use oxc_span::Span;
use std::sync::Arc;

use crate::ExportName;
use fallow_types::extract::{NamespaceObjectAlias, VisibilityTag};
use fallow_types::suppress::{PolicyRuleSuppression, SuppressionScope, SuppressionTarget};

use crate::cache::types::{
    CachedDynamicImport, CachedDynamicImportPattern, CachedExport, CachedImport,
    CachedInlineThreshold, CachedInlineThresholdProblem, CachedLocalTypeDeclaration, CachedMember,
    CachedNamespaceObjectAlias, CachedPublicSignatureTypeReference, CachedRangeMarkerProblem,
    CachedReExport, CachedRequireCall, CachedSuppression, CachedUnknownSuppressionKind,
    IMPORT_KIND_DEFAULT, IMPORT_KIND_NAMED, IMPORT_KIND_NAMESPACE, IMPORT_KIND_SIDE_EFFECT,
};

#[derive(Debug, Clone)]
pub(in crate::cache) struct Rows {
    pub(in crate::cache) exports: Arc<[crate::ExportInfo]>,
    pub(in crate::cache) imports: Box<[crate::ImportInfo]>,
    pub(in crate::cache) re_exports: Box<[crate::ReExportInfo]>,
    pub(in crate::cache) dynamic_imports: Box<[crate::DynamicImportInfo]>,
    pub(in crate::cache) dynamic_import_patterns: Box<[crate::DynamicImportPattern]>,
    pub(in crate::cache) require_calls: Box<[crate::RequireCallInfo]>,
    pub(in crate::cache) suppressions: Box<[crate::suppress::Suppression]>,
    pub(in crate::cache) local_type_declarations: Box<[crate::LocalTypeDeclaration]>,
    pub(in crate::cache) public_signature_type_references:
        Box<[crate::PublicSignatureTypeReference]>,
    pub(in crate::cache) namespace_object_aliases: Box<[NamespaceObjectAlias]>,
    pub(in crate::cache) suppression_extras: Option<Box<fallow_types::extract::SuppressionExtras>>,
}

impl From<&crate::ModuleInfo> for Rows {
    fn from(module: &crate::ModuleInfo) -> Self {
        Self {
            exports: Arc::clone(&module.exports),
            imports: module.imports.as_slice().into(),
            re_exports: module.re_exports.as_slice().into(),
            dynamic_imports: module.dynamic_imports.as_slice().into(),
            dynamic_import_patterns: module.dynamic_import_patterns.as_slice().into(),
            require_calls: module.require_calls.as_slice().into(),
            suppressions: module.suppressions.as_slice().into(),
            local_type_declarations: module.local_type_declarations.as_slice().into(),
            public_signature_type_references: module
                .public_signature_type_references
                .as_slice()
                .into(),
            namespace_object_aliases: module.namespace_object_aliases.as_slice().into(),
            suppression_extras: Clone::clone(&module.suppression_extras),
        }
    }
}

// Both directions must use the same field order. The writer borrows strings
// for one entry at a time. The reader moves each string into its native row.
macro_rules! wire_rows {
    ($($name:ident: $record:ident),* $(,)?) => {
        #[derive(Encode)]
        pub(in crate::cache) struct RowView<'a> {
            $($name: Vec<$record<&'a str>>,)*
        }

        #[derive(Decode)]
        pub(in crate::cache) struct DecodedRows {
            $(pub(in crate::cache) $name: Vec<$record>,)*
        }
    }
}

wire_rows! {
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

// Bitcode gives the view one encoder for every borrow lifetime. Write each
// view directly to the outer encoder so that the store can batch its columns.
impl Encode for Rows {
    type Encoder = <RowView<'static> as Encode>::Encoder;
}

impl bitcode::__private::Encoder<Rows> for <RowView<'static> as Encode>::Encoder {
    fn encode(&mut self, rows: &Rows) {
        self.encode(&RowView::from(rows));
    }
}

// The box decoder uses From to convert the decoded value to its owner.
impl<'a> Decode<'a> for Rows {
    type Decoder = <Box<DecodedRows> as Decode<'a>>::Decoder;
}

impl From<DecodedRows> for Rows {
    fn from(rows: DecodedRows) -> Self {
        Self {
            exports: cached_exports_to_module(rows.exports).into(),
            imports: cached_imports_to_module(rows.imports).into_boxed_slice(),
            re_exports: cached_re_exports_to_module(rows.re_exports).into_boxed_slice(),
            dynamic_imports: cached_dynamic_imports_to_module(rows.dynamic_imports)
                .into_boxed_slice(),
            dynamic_import_patterns: cached_dynamic_patterns_to_module(
                rows.dynamic_import_patterns,
            )
            .into_boxed_slice(),
            require_calls: cached_require_calls_to_module(rows.require_calls).into_boxed_slice(),
            suppressions: cached_suppressions_to_module(rows.suppressions).into_boxed_slice(),
            suppression_extras: fallow_types::extract::SuppressionExtras {
                unknown_suppression_kinds: cached_unknown_suppressions_to_module(
                    rows.unknown_suppression_kinds,
                ),
                range_marker_problems: cached_range_problems_to_module(rows.range_marker_problems),
                inline_threshold_overrides: cached_inline_thresholds_to_module(
                    rows.inline_thresholds,
                    rows.inline_threshold_problems,
                ),
            }
            .into_option(),
            local_type_declarations: cached_local_types_to_module(rows.local_type_declarations)
                .into_boxed_slice(),
            public_signature_type_references: cached_signature_refs_to_module(
                rows.public_signature_type_references,
            )
            .into_boxed_slice(),
            namespace_object_aliases: cached_namespace_aliases_to_module(
                rows.namespace_object_aliases,
            )
            .into_boxed_slice(),
        }
    }
}

impl<'a> From<&'a Rows> for RowView<'a> {
    fn from(rows: &'a Rows) -> Self {
        let extras = rows.suppression_extras.as_deref();
        Self {
            exports: module_exports_to_cached(&rows.exports),
            imports: module_imports_to_cached(&rows.imports),
            re_exports: module_re_exports_to_cached(&rows.re_exports),
            dynamic_imports: module_dynamic_imports_to_cached(&rows.dynamic_imports),
            dynamic_import_patterns: module_dynamic_patterns_to_cached(
                &rows.dynamic_import_patterns,
            ),
            require_calls: module_require_calls_to_cached(&rows.require_calls),
            suppressions: module_suppressions_to_cached(&rows.suppressions),
            unknown_suppression_kinds: module_unknown_suppressions_to_cached(
                extras.map_or(&[], |e| e.unknown_suppression_kinds.as_slice()),
            ),
            range_marker_problems: module_range_problems_to_cached(
                extras.map_or(&[], |e| e.range_marker_problems.as_slice()),
            ),
            local_type_declarations: module_local_types_to_cached(&rows.local_type_declarations),
            public_signature_type_references: module_signature_refs_to_cached(
                &rows.public_signature_type_references,
            ),
            namespace_object_aliases: module_namespace_aliases_to_cached(
                &rows.namespace_object_aliases,
            ),
            inline_thresholds: extras
                .into_iter()
                .flat_map(|e| &e.inline_threshold_overrides.entries)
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
            inline_threshold_problems: extras
                .into_iter()
                .flat_map(|e| &e.inline_threshold_overrides.problems)
                .map(|problem| CachedInlineThresholdProblem {
                    line: problem.line,
                    kind: problem.kind.to_code(),
                    token: problem.token.as_deref(),
                })
                .collect(),
        }
    }
}

fn cached_exports_to_module(exports: Vec<CachedExport>) -> Vec<crate::ExportInfo> {
    exports
        .into_iter()
        .map(|export| {
            let mut export_info = crate::ExportInfo::new(
                if export.is_default {
                    ExportName::Default
                } else {
                    ExportName::Named(export.name)
                },
                export.is_type_only,
                Span::new(export.span_start, export.span_end),
            )
            .with_local_name(export.local_name);
            export_info.visibility = visibility_from_cached(export.visibility);
            if export.is_side_effect_used {
                export_info.mark_side_effect_used();
            }
            if export.is_component_instance {
                export_info.mark_component_instance();
            }
            if export.deprecated {
                export_info.mark_deprecated(export.deprecated_reason.map(String::into_boxed_str));
            }
            export_info.set_members(
                export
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
                        is_declaration_only: member.is_declaration_only,
                    })
                    .collect(),
            );
            if let Some(value) = export.super_class {
                export_info.set_super_class(value);
            }
            if let Some(value) = export.expected_unused_reason {
                export_info.set_expected_unused_reason(value);
            }
            export_info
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

fn imported_name_to_cached(imported_name: crate::ImportedName<&str>) -> (u8, &str) {
    match imported_name {
        crate::ImportedName::Named(name) => (IMPORT_KIND_NAMED, name),
        crate::ImportedName::Default => (IMPORT_KIND_DEFAULT, ""),
        crate::ImportedName::Namespace => (IMPORT_KIND_NAMESPACE, ""),
        crate::ImportedName::SideEffect => (IMPORT_KIND_SIDE_EFFECT, ""),
    }
}

fn cached_imports_to_module(imports: Vec<CachedImport>) -> Vec<crate::ImportInfo> {
    imports
        .into_iter()
        .map(|import| {
            match import.local_name {
                Some(local) => crate::ImportInfo::new(
                    import.source,
                    cached_to_imported_name(import.kind, import.imported_name),
                    local,
                ),
                None => crate::ImportInfo::named(import.source, import.imported_name),
            }
            .with_spans(
                Span::new(import.span_start, import.span_end),
                Span::new(import.source_span_start, import.source_span_end),
                Span::new(import.statement_span_start, import.statement_span_end),
            )
            .with_type_only(import.is_type_only)
            .with_type_only_star(import.is_type_only_star)
            .with_style(import.style)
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
            } else if suppression.kind == crate::suppress::Rule::PolicyViolation.cache_index()
                && !suppression.policy_pack.is_empty()
                && !suppression.policy_rule_id.is_empty()
            {
                Some(SuppressionTarget::PolicyRule(PolicyRuleSuppression::new(
                    suppression.policy_pack,
                    suppression.policy_rule_id,
                )))
            } else {
                SuppressionTarget::from_cache_index(suppression.kind)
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
            is_type_only: export.is_type_only(),
            is_side_effect_used: export.is_side_effect_used(),
            is_component_instance: export.is_component_instance(),
            visibility: export.visibility as u8,
            expected_unused_reason: export.expected_unused_reason(),
            deprecated: export.deprecated(),
            deprecated_reason: export.deprecated_reason(),
            local_name: export.local_name(),
            span_start: export.span.start,
            span_end: export.span.end,
            members: export
                .members()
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
                    is_declaration_only: member.is_declaration_only,
                })
                .collect(),
            super_class: export.super_class(),
        })
        .collect()
}

fn module_imports_to_cached(imports: &[crate::ImportInfo]) -> Vec<CachedImport<&str>> {
    imports
        .iter()
        .map(|import| {
            let (kind, imported_name) = imported_name_to_cached(import.imported_name());
            CachedImport {
                source: import.source.as_str(),
                imported_name,
                local_name: import.explicit_local_name(),
                is_type_only: import.is_type_only,
                is_type_only_star: import.is_type_only_star,
                style: import.style,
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
            let (import_kind, imported_name) =
                imported_name_to_cached(pattern.imported_name.as_borrowed());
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
                Some(SuppressionTarget::Group(group)) => {
                    (group.cache_index(), Default::default(), Default::default())
                }
                Some(SuppressionTarget::Finding(kind)) => (kind.cache_index(), "", ""),
                Some(SuppressionTarget::PolicyRule(target)) => (
                    crate::suppress::Rule::PolicyViolation.cache_index(),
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
