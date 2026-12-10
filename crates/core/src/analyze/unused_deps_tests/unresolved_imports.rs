use super::helpers::*;

fn unresolved_import(specifier: &str) -> ResolvedImport {
    ResolvedImport {
        info: ImportInfo {
            source: specifier.to_string(),
            imported_name: ImportedName::Named("value".to_string()),
            local_name: "value".to_string(),
            is_type_only: false,
            is_type_only_star: false,
            from_style: false,
            span: oxc_span::Span::default(),
            source_span: oxc_span::Span::default(),
            statement_span: oxc_span::Span::default(),
        },
        target: ResolveResult::Unresolvable(specifier.to_string()),
    }
}

#[test]
fn unresolved_import_detected() {
    let resolved_modules = vec![ResolvedModule {
        file_id: FileId(0),
        path: PathBuf::from("/project/src/index.ts"),
        exports: vec![].into(),
        re_exports: vec![],
        resolved_imports: vec![ResolvedImport {
            info: ImportInfo {
                source: "./missing-file".to_string(),
                imported_name: ImportedName::Named("foo".to_string()),
                local_name: "foo".to_string(),
                is_type_only: false,
                is_type_only_star: false,
                from_style: false,
                span: oxc_span::Span::new(0, 30),
                source_span: oxc_span::Span::default(),
                statement_span: oxc_span::Span::default(),
            },
            target: ResolveResult::Unresolvable("./missing-file".to_string()),
        }],
        resolved_dynamic_imports: vec![],
        resolved_dynamic_patterns: vec![],
        member_accesses: vec![].into(),
        semantic_facts: std::sync::Arc::default(),
        whole_object_uses: std::sync::Arc::default(),
        has_cjs_exports: false,
        has_angular_component_template_url: false,
        unused_import_bindings: FxHashSet::default(),
        type_referenced_import_bindings: vec![],
        value_referenced_import_bindings: vec![],
        namespace_object_aliases: vec![],
        exported_factory_returns: std::sync::Arc::default(),
        exported_factory_return_object_shapes: std::sync::Arc::default(),
        type_member_types: std::sync::Arc::default(),
        missing_export_targets: vec![],
        resolved_augmentations: Vec::new(),
        multiline_statement_spans: Box::default(),
    }];

    let config = test_config(PathBuf::from("/project"));
    let suppressions = SuppressionContext::empty();
    let line_offsets: LineOffsetsMap<'_> = FxHashMap::default();

    let unresolved = find_unresolved_imports(
        &resolved_modules,
        &config,
        &suppressions,
        &[],
        &[],
        &[],
        &[],
        &line_offsets,
    );

    assert_eq!(unresolved.len(), 1);
    assert_eq!(unresolved[0].specifier, "./missing-file");
}

#[test]
fn ignore_unresolved_imports_filters_raw_specifier_globs() {
    let resolved_modules = vec![ResolvedModule {
        file_id: FileId(0),
        path: PathBuf::from("/project/src/index.ts"),
        exports: vec![].into(),
        re_exports: vec![],
        resolved_imports: vec![
            unresolved_import("@example/icons"),
            unresolved_import("@example/icons/metadata"),
            unresolved_import("../generated/client"),
            unresolved_import("@example/icons-extra"),
            unresolved_import("./still-missing"),
        ],
        resolved_dynamic_imports: vec![unresolved_import("@example/icons/dynamic")],
        resolved_dynamic_patterns: vec![],
        member_accesses: vec![].into(),
        semantic_facts: std::sync::Arc::default(),
        whole_object_uses: std::sync::Arc::default(),
        has_cjs_exports: false,
        has_angular_component_template_url: false,
        unused_import_bindings: FxHashSet::default(),
        type_referenced_import_bindings: vec![],
        value_referenced_import_bindings: vec![],
        namespace_object_aliases: vec![],
        exported_factory_returns: std::sync::Arc::default(),
        exported_factory_return_object_shapes: std::sync::Arc::default(),
        type_member_types: std::sync::Arc::default(),
        missing_export_targets: vec![],
        resolved_augmentations: Vec::new(),
        multiline_statement_spans: Box::default(),
    }];

    let mut config = test_config(PathBuf::from("/project"));
    config.ignore_unresolved_imports = ["@example/icons", "@example/icons/**", "../generated/**"]
        .into_iter()
        .map(|pattern| {
            fallow_config::try_compile_matcher(
                &globset::Glob::new(pattern).expect("test glob should compile"),
            )
            .expect("test glob compiles")
        })
        .collect();
    let suppressions = SuppressionContext::empty();
    let line_offsets: LineOffsetsMap<'_> = FxHashMap::default();

    let unresolved = find_unresolved_imports(
        &resolved_modules,
        &config,
        &suppressions,
        &[],
        &[],
        &[],
        &[],
        &line_offsets,
    );
    let specifiers: Vec<&str> = unresolved
        .iter()
        .map(|import| import.specifier.as_str())
        .collect();

    assert_eq!(
        specifiers,
        vec!["@example/icons-extra", "./still-missing"],
        "only configured raw specifier globs should be suppressed"
    );
}

#[test]
fn ignore_unresolved_imports_matches_leading_dot_slash_specifiers() {
    let resolved_modules = vec![ResolvedModule {
        file_id: FileId(0),
        path: PathBuf::from("/project/src/index.ts"),
        exports: vec![].into(),
        re_exports: vec![],
        resolved_imports: vec![
            unresolved_import("./generated/output-contract.js"),
            unresolved_import("./generated/other.js"),
            unresolved_import("./still-missing"),
        ],
        resolved_dynamic_imports: vec![],
        resolved_dynamic_patterns: vec![],
        member_accesses: vec![].into(),
        semantic_facts: std::sync::Arc::default(),
        whole_object_uses: std::sync::Arc::default(),
        has_cjs_exports: false,
        has_angular_component_template_url: false,
        unused_import_bindings: FxHashSet::default(),
        type_referenced_import_bindings: vec![],
        value_referenced_import_bindings: vec![],
        namespace_object_aliases: vec![],
        exported_factory_returns: std::sync::Arc::default(),
        exported_factory_return_object_shapes: std::sync::Arc::default(),
        type_member_types: std::sync::Arc::default(),
        missing_export_targets: vec![],
        resolved_augmentations: Vec::new(),
        multiline_statement_spans: Box::default(),
    }];

    // Resolve through the real config pipeline so the leading "./" strip
    // applied at pattern compile time (#1385) is part of the test.
    let config = FallowConfig {
        ignore_unresolved_imports: vec![
            "./generated/output-contract.js".to_string(),
            "generated/other.js".to_string(),
        ],
        ..Default::default()
    };
    let config = config.resolve(
        PathBuf::from("/project"),
        OutputFormat::Human,
        1,
        true,
        true,
        None,
    );
    let suppressions = SuppressionContext::empty();
    let line_offsets: LineOffsetsMap<'_> = FxHashMap::default();

    let unresolved = find_unresolved_imports(
        &resolved_modules,
        &config,
        &suppressions,
        &[],
        &[],
        &[],
        &[],
        &line_offsets,
    );
    let specifiers: Vec<&str> = unresolved
        .iter()
        .map(|import| import.specifier.as_str())
        .collect();

    assert_eq!(
        specifiers,
        vec!["./still-missing"],
        "both ./-prefixed and bare ignore entries should silence ./-prefixed specifiers"
    );
}

#[test]
fn multi_binding_re_export_reports_one_unresolved_finding_per_specifier() {
    let re_export = |imported: &str, span_start: u32| ResolvedReExport {
        info: ReExportInfo {
            source: "./missing.js".to_string(),
            imported_name: imported.to_string(),
            exported_name: imported.to_string(),
            is_type_only: true,
            span: oxc_span::Span::new(span_start, span_start + 1),
            statement_span: oxc_span::Span::new(0, 0),
            source_span: oxc_span::Span::new(0, 0),
            visibility: fallow_types::extract::VisibilityTag::None,
            expected_unused_reason: None,
        },
        target: ResolveResult::Unresolvable("./missing.js".to_string()),
    };

    let resolved_modules = vec![ResolvedModule {
        file_id: FileId(0),
        path: PathBuf::from("/project/src/index.ts"),
        exports: vec![].into(),
        re_exports: vec![re_export("A", 10), re_export("B", 20), re_export("C", 30)],
        resolved_imports: vec![unresolved_import("./also-missing")],
        resolved_dynamic_imports: vec![],
        resolved_dynamic_patterns: vec![],
        member_accesses: vec![].into(),
        semantic_facts: std::sync::Arc::default(),
        whole_object_uses: std::sync::Arc::default(),
        has_cjs_exports: false,
        has_angular_component_template_url: false,
        unused_import_bindings: FxHashSet::default(),
        type_referenced_import_bindings: vec![],
        value_referenced_import_bindings: vec![],
        namespace_object_aliases: vec![],
        exported_factory_returns: std::sync::Arc::default(),
        exported_factory_return_object_shapes: std::sync::Arc::default(),
        type_member_types: std::sync::Arc::default(),
        missing_export_targets: vec![],
        resolved_augmentations: Vec::new(),
        multiline_statement_spans: Box::default(),
    }];

    let config = test_config(PathBuf::from("/project"));
    let suppressions = SuppressionContext::empty();
    let line_offsets: LineOffsetsMap<'_> = FxHashMap::default();

    let unresolved = find_unresolved_imports(
        &resolved_modules,
        &config,
        &suppressions,
        &[],
        &[],
        &[],
        &[],
        &line_offsets,
    );
    let specifiers: Vec<&str> = unresolved
        .iter()
        .map(|import| import.specifier.as_str())
        .collect();

    assert_eq!(
        specifiers,
        vec!["./also-missing", "./missing.js"],
        "one finding per unresolvable specifier per module, in source-edge order"
    );
}

/// Simulated file for the multi-line re-export statement tests:
///
/// ```text
/// 1 | export type {
/// 2 |   Alpha,
/// 3 |   Beta,
/// 4 |   Gamma,
/// 5 | } from "./missing.js";
/// ```
///
/// Line-start byte offsets: 0, 14, 23, 31, 40. The statement spans bytes
/// 0..62 and the source literal spans bytes 47..61 (line 5, column 7).
const MULTI_LINE_RE_EXPORT_LINE_OFFSETS: [u32; 5] = [0, 14, 23, 31, 40];

fn multi_line_re_export(imported: &str, span_start: u32) -> ResolvedReExport {
    ResolvedReExport {
        info: ReExportInfo {
            source: "./missing.js".to_string(),
            imported_name: imported.to_string(),
            exported_name: imported.to_string(),
            is_type_only: true,
            span: oxc_span::Span::new(span_start, span_start + 5),
            statement_span: oxc_span::Span::new(0, 62),
            source_span: oxc_span::Span::new(47, 61),
            visibility: fallow_types::extract::VisibilityTag::None,
            expected_unused_reason: None,
        },
        target: ResolveResult::Unresolvable("./missing.js".to_string()),
    }
}

fn multi_line_re_export_module() -> ResolvedModule {
    ResolvedModule {
        file_id: FileId(0),
        path: PathBuf::from("/project/src/index.ts"),
        re_exports: vec![
            multi_line_re_export("Alpha", 16),
            multi_line_re_export("Beta", 25),
            multi_line_re_export("Gamma", 33),
        ],
        ..ResolvedModule::default()
    }
}

#[test]
fn multi_line_re_export_anchors_on_the_specifier_line() {
    let resolved_modules = vec![multi_line_re_export_module()];
    let config = test_config(PathBuf::from("/project"));
    let suppressions = SuppressionContext::empty();
    let mut line_offsets: LineOffsetsMap<'_> = FxHashMap::default();
    line_offsets.insert(FileId(0), MULTI_LINE_RE_EXPORT_LINE_OFFSETS.as_slice());

    let unresolved = find_unresolved_imports(
        &resolved_modules,
        &config,
        &suppressions,
        &[],
        &[],
        &[],
        &[],
        &line_offsets,
    );

    assert_eq!(unresolved.len(), 1, "one finding for the whole statement");
    assert_eq!(unresolved[0].specifier, "./missing.js");
    assert_eq!(
        unresolved[0].line, 5,
        "the finding anchors on the specifier line, not a binding line"
    );
    assert_eq!(unresolved[0].col, 7);
    assert_eq!(unresolved[0].specifier_col, 7);
}

#[test]
fn one_suppression_above_the_statement_covers_the_multi_line_re_export() {
    let resolved_modules = vec![multi_line_re_export_module()];
    let config = test_config(PathBuf::from("/project"));
    // `// fallow-ignore-next-line unresolved-import` above the statement
    // targets the statement's first line, four lines above the anchor.
    let supps = vec![Suppression::issue(
        1,
        0,
        suppress::IssueKind::UnresolvedImport,
    )];
    let mut supp_map: FxHashMap<FileId, &[Suppression]> = FxHashMap::default();
    supp_map.insert(FileId(0), &supps);
    let suppressions = SuppressionContext::from_map(supp_map);
    let mut line_offsets: LineOffsetsMap<'_> = FxHashMap::default();
    line_offsets.insert(FileId(0), MULTI_LINE_RE_EXPORT_LINE_OFFSETS.as_slice());

    let unresolved = find_unresolved_imports(
        &resolved_modules,
        &config,
        &suppressions,
        &[],
        &[],
        &[],
        &[],
        &line_offsets,
    );

    assert!(
        unresolved.is_empty(),
        "one suppression above the statement should cover the whole statement"
    );
}

#[test]
fn suppressed_anchor_statement_retires_the_specifier_for_the_module() {
    let mut module = multi_line_re_export_module();
    // Second single-line statement on line 6 repeating the same specifier:
    // `export { Zeta } from "./missing.js";` at bytes 63..100.
    module.re_exports.push(ResolvedReExport {
        info: ReExportInfo {
            source: "./missing.js".to_string(),
            imported_name: "Zeta".to_string(),
            exported_name: "Zeta".to_string(),
            is_type_only: false,
            span: oxc_span::Span::new(72, 76),
            statement_span: oxc_span::Span::new(63, 100),
            source_span: oxc_span::Span::new(84, 98),
            visibility: fallow_types::extract::VisibilityTag::None,
            expected_unused_reason: None,
        },
        target: ResolveResult::Unresolvable("./missing.js".to_string()),
    });
    let resolved_modules = vec![module];
    let config = test_config(PathBuf::from("/project"));
    let supps = vec![Suppression::issue(
        1,
        0,
        suppress::IssueKind::UnresolvedImport,
    )];
    let mut supp_map: FxHashMap<FileId, &[Suppression]> = FxHashMap::default();
    supp_map.insert(FileId(0), &supps);
    let suppressions = SuppressionContext::from_map(supp_map);
    let offsets = vec![0, 14, 23, 31, 40, 63];
    let mut line_offsets: LineOffsetsMap<'_> = FxHashMap::default();
    line_offsets.insert(FileId(0), offsets.as_slice());

    let unresolved = find_unresolved_imports(
        &resolved_modules,
        &config,
        &suppressions,
        &[],
        &[],
        &[],
        &[],
        &line_offsets,
    );

    assert!(
        unresolved.is_empty(),
        "suppressing the anchored statement retires the deduped specifier instead of moving the finding to the next statement"
    );
}

#[test]
fn single_line_re_export_keeps_the_statement_line_anchor() {
    // `export { A } from "./missing.js";` entirely on line 1: binding at
    // bytes 9..10, source literal at bytes 19..33.
    let resolved_modules = vec![ResolvedModule {
        file_id: FileId(0),
        path: PathBuf::from("/project/src/index.ts"),
        re_exports: vec![ResolvedReExport {
            info: ReExportInfo {
                source: "./missing.js".to_string(),
                imported_name: "A".to_string(),
                exported_name: "A".to_string(),
                is_type_only: false,
                span: oxc_span::Span::new(9, 10),
                statement_span: oxc_span::Span::new(0, 34),
                source_span: oxc_span::Span::new(19, 33),
                visibility: fallow_types::extract::VisibilityTag::None,
                expected_unused_reason: None,
            },
            target: ResolveResult::Unresolvable("./missing.js".to_string()),
        }],
        ..ResolvedModule::default()
    }];
    let config = test_config(PathBuf::from("/project"));
    let suppressions = SuppressionContext::empty();
    let offsets = vec![0];
    let mut line_offsets: LineOffsetsMap<'_> = FxHashMap::default();
    line_offsets.insert(FileId(0), offsets.as_slice());

    let unresolved = find_unresolved_imports(
        &resolved_modules,
        &config,
        &suppressions,
        &[],
        &[],
        &[],
        &[],
        &line_offsets,
    );

    assert_eq!(unresolved.len(), 1);
    assert_eq!(unresolved[0].line, 1);
    assert_eq!(
        unresolved[0].col, 9,
        "single-line statements keep the declaration column"
    );
    assert_eq!(
        unresolved[0].specifier_col, 19,
        "the specifier column points at the source literal"
    );
}

#[test]
fn unresolved_dynamic_import_detected_with_real_location() {
    let resolved_modules = vec![ResolvedModule {
        file_id: FileId(0),
        path: PathBuf::from("/project/src/index.ts"),
        exports: vec![].into(),
        re_exports: vec![],
        resolved_imports: vec![],
        resolved_dynamic_imports: vec![ResolvedImport {
            info: ImportInfo {
                source: "./missing-dynamic".to_string(),
                imported_name: ImportedName::SideEffect,
                local_name: String::new(),
                is_type_only: false,
                is_type_only_star: false,
                from_style: false,
                span: oxc_span::Span::new(14, 41),
                source_span: oxc_span::Span::default(),
                statement_span: oxc_span::Span::default(),
            },
            target: ResolveResult::Unresolvable("./missing-dynamic".to_string()),
        }],
        resolved_dynamic_patterns: vec![],
        member_accesses: vec![].into(),
        semantic_facts: std::sync::Arc::default(),
        whole_object_uses: std::sync::Arc::default(),
        has_cjs_exports: false,
        has_angular_component_template_url: false,
        unused_import_bindings: FxHashSet::default(),
        type_referenced_import_bindings: vec![],
        value_referenced_import_bindings: vec![],
        namespace_object_aliases: vec![],
        exported_factory_returns: std::sync::Arc::default(),
        exported_factory_return_object_shapes: std::sync::Arc::default(),
        type_member_types: std::sync::Arc::default(),
        missing_export_targets: vec![],
        resolved_augmentations: Vec::new(),
        multiline_statement_spans: Box::default(),
    }];

    let config = test_config(PathBuf::from("/project"));
    let suppressions = SuppressionContext::empty();
    let offsets = vec![0, 12];
    let mut line_offsets: LineOffsetsMap<'_> = FxHashMap::default();
    line_offsets.insert(FileId(0), offsets.as_slice());

    let unresolved = find_unresolved_imports(
        &resolved_modules,
        &config,
        &suppressions,
        &[],
        &[],
        &[],
        &[],
        &line_offsets,
    );

    assert_eq!(unresolved.len(), 1);
    assert_eq!(unresolved[0].specifier, "./missing-dynamic");
    assert_eq!(unresolved[0].line, 2);
    assert_eq!(unresolved[0].col, 2);
}

#[test]
fn unresolved_platform_builtins_not_reported() {
    let specs = [
        "node:url",
        "node:process",
        "node:fs/promises",
        "bun:sqlite",
        "cloudflare:workers",
        "sass:math",
        "std/path",
        "node:not-real",
        "url-parse",
        "path-browserify",
    ];
    let resolved_imports: Vec<ResolvedImport> = specs
        .iter()
        .enumerate()
        .map(|(index, spec)| ResolvedImport {
            info: ImportInfo {
                source: (*spec).to_string(),
                imported_name: ImportedName::Named(format!("import_{index}")),
                local_name: format!("import_{index}"),
                is_type_only: false,
                is_type_only_star: false,
                from_style: false,
                span: oxc_span::Span::default(),
                source_span: oxc_span::Span::default(),
                statement_span: oxc_span::Span::default(),
            },
            target: ResolveResult::Unresolvable((*spec).to_string()),
        })
        .collect();

    let resolved_modules = vec![ResolvedModule {
        file_id: FileId(0),
        path: PathBuf::from("/project/src/index.ts"),
        exports: vec![].into(),
        re_exports: vec![],
        resolved_imports,
        resolved_dynamic_imports: vec![],
        resolved_dynamic_patterns: vec![],
        member_accesses: vec![].into(),
        semantic_facts: std::sync::Arc::default(),
        whole_object_uses: std::sync::Arc::default(),
        has_cjs_exports: false,
        has_angular_component_template_url: false,
        unused_import_bindings: FxHashSet::default(),
        type_referenced_import_bindings: vec![],
        value_referenced_import_bindings: vec![],
        namespace_object_aliases: vec![],
        exported_factory_returns: std::sync::Arc::default(),
        exported_factory_return_object_shapes: std::sync::Arc::default(),
        type_member_types: std::sync::Arc::default(),
        missing_export_targets: vec![],
        resolved_augmentations: Vec::new(),
        multiline_statement_spans: Box::default(),
    }];

    let config = test_config(PathBuf::from("/project"));
    let suppressions = SuppressionContext::empty();
    let line_offsets: LineOffsetsMap<'_> = FxHashMap::default();

    let unresolved = find_unresolved_imports(
        &resolved_modules,
        &config,
        &suppressions,
        &[],
        &[],
        &[],
        &[],
        &line_offsets,
    );
    let unresolved_specifiers: Vec<&str> = unresolved
        .iter()
        .map(|import| import.specifier.as_str())
        .collect();

    assert_eq!(
        unresolved_specifiers,
        ["node:not-real", "url-parse", "path-browserify"]
    );
}

#[test]
fn unresolved_virtual_module_not_reported() {
    let resolved_modules = vec![ResolvedModule {
        file_id: FileId(0),
        path: PathBuf::from("/project/src/index.ts"),
        exports: vec![].into(),
        re_exports: vec![],
        resolved_imports: vec![ResolvedImport {
            info: ImportInfo {
                source: "virtual:generated-pages".to_string(),
                imported_name: ImportedName::Named("pages".to_string()),
                local_name: "pages".to_string(),
                is_type_only: false,
                is_type_only_star: false,
                from_style: false,
                span: oxc_span::Span::new(0, 40),
                source_span: oxc_span::Span::default(),
                statement_span: oxc_span::Span::default(),
            },
            target: ResolveResult::Unresolvable("virtual:generated-pages".to_string()),
        }],
        resolved_dynamic_imports: vec![],
        resolved_dynamic_patterns: vec![],
        member_accesses: vec![].into(),
        semantic_facts: std::sync::Arc::default(),
        whole_object_uses: std::sync::Arc::default(),
        has_cjs_exports: false,
        has_angular_component_template_url: false,
        unused_import_bindings: FxHashSet::default(),
        type_referenced_import_bindings: vec![],
        value_referenced_import_bindings: vec![],
        namespace_object_aliases: vec![],
        exported_factory_returns: std::sync::Arc::default(),
        exported_factory_return_object_shapes: std::sync::Arc::default(),
        type_member_types: std::sync::Arc::default(),
        missing_export_targets: vec![],
        resolved_augmentations: Vec::new(),
        multiline_statement_spans: Box::default(),
    }];

    let config = test_config(PathBuf::from("/project"));
    let suppressions = SuppressionContext::empty();
    let line_offsets: LineOffsetsMap<'_> = FxHashMap::default();

    let unresolved = find_unresolved_imports(
        &resolved_modules,
        &config,
        &suppressions,
        &[],
        &[],
        &[],
        &[],
        &line_offsets,
    );

    assert!(
        unresolved.is_empty(),
        "virtual: module imports should not be flagged as unresolved"
    );
}

#[test]
fn unresolved_import_with_virtual_prefix_not_reported() {
    let resolved_modules = vec![ResolvedModule {
        file_id: FileId(0),
        path: PathBuf::from("/project/src/index.ts"),
        exports: vec![].into(),
        re_exports: vec![],
        resolved_imports: vec![ResolvedImport {
            info: ImportInfo {
                source: "#imports".to_string(),
                imported_name: ImportedName::Named("useRouter".to_string()),
                local_name: "useRouter".to_string(),
                is_type_only: false,
                is_type_only_star: false,
                from_style: false,
                span: oxc_span::Span::new(0, 25),
                source_span: oxc_span::Span::default(),
                statement_span: oxc_span::Span::default(),
            },
            target: ResolveResult::Unresolvable("#imports".to_string()),
        }],
        resolved_dynamic_imports: vec![],
        resolved_dynamic_patterns: vec![],
        member_accesses: vec![].into(),
        semantic_facts: std::sync::Arc::default(),
        whole_object_uses: std::sync::Arc::default(),
        has_cjs_exports: false,
        has_angular_component_template_url: false,
        unused_import_bindings: FxHashSet::default(),
        type_referenced_import_bindings: vec![],
        value_referenced_import_bindings: vec![],
        namespace_object_aliases: vec![],
        exported_factory_returns: std::sync::Arc::default(),
        exported_factory_return_object_shapes: std::sync::Arc::default(),
        type_member_types: std::sync::Arc::default(),
        missing_export_targets: vec![],
        resolved_augmentations: Vec::new(),
        multiline_statement_spans: Box::default(),
    }];

    let config = test_config(PathBuf::from("/project"));
    let suppressions = SuppressionContext::empty();
    let line_offsets: LineOffsetsMap<'_> = FxHashMap::default();

    let unresolved = find_unresolved_imports(
        &resolved_modules,
        &config,
        &suppressions,
        &["#"], // Nuxt-style virtual prefix
        &[],
        &[],
        &[],
        &line_offsets,
    );

    assert!(
        unresolved.is_empty(),
        "imports matching virtual_prefixes should not be flagged as unresolved"
    );
}

#[test]
fn unresolved_tanstack_start_virtual_imports_not_reported() {
    let resolved_modules = vec![ResolvedModule {
        file_id: FileId(0),
        path: PathBuf::from("/project/src/router-manifest.ts"),
        exports: vec![].into(),
        re_exports: vec![],
        resolved_imports: [
            "tanstack-start-manifest:v",
            "tanstack-start-injected-head-scripts:v",
        ]
        .into_iter()
        .enumerate()
        .map(|(index, spec)| ResolvedImport {
            info: ImportInfo {
                source: spec.to_string(),
                imported_name: ImportedName::Named("default".to_string()),
                local_name: format!("virtual_{index}"),
                is_type_only: false,
                is_type_only_star: false,
                from_style: false,
                span: oxc_span::Span::new(0, 15),
                source_span: oxc_span::Span::default(),
                statement_span: oxc_span::Span::default(),
            },
            target: ResolveResult::Unresolvable(spec.to_string()),
        })
        .collect(),
        resolved_dynamic_imports: vec![],
        resolved_dynamic_patterns: vec![],
        member_accesses: vec![].into(),
        semantic_facts: std::sync::Arc::default(),
        whole_object_uses: std::sync::Arc::default(),
        has_cjs_exports: false,
        has_angular_component_template_url: false,
        unused_import_bindings: FxHashSet::default(),
        type_referenced_import_bindings: vec![],
        value_referenced_import_bindings: vec![],
        namespace_object_aliases: vec![],
        exported_factory_returns: std::sync::Arc::default(),
        exported_factory_return_object_shapes: std::sync::Arc::default(),
        type_member_types: std::sync::Arc::default(),
        missing_export_targets: vec![],
        resolved_augmentations: Vec::new(),
        multiline_statement_spans: Box::default(),
    }];

    let config = test_config(PathBuf::from("/project"));
    let suppressions = SuppressionContext::empty();
    let line_offsets: LineOffsetsMap<'_> = FxHashMap::default();

    let unresolved = find_unresolved_imports(
        &resolved_modules,
        &config,
        &suppressions,
        &[
            "tanstack-start-manifest:",
            "tanstack-start-injected-head-scripts:",
        ],
        &[],
        &[],
        &[],
        &line_offsets,
    );

    assert!(
        unresolved.is_empty(),
        "TanStack Start virtual imports should not be flagged as unresolved"
    );
}

#[test]
fn unresolved_import_suppressed_by_generated_import_pattern() {
    let resolved_modules = vec![ResolvedModule {
        file_id: FileId(0),
        path: PathBuf::from("/project/src/routes/+page.ts"),
        exports: vec![].into(),
        re_exports: vec![],
        resolved_imports: vec![
            ResolvedImport {
                info: ImportInfo {
                    source: "./$types".to_string(),
                    imported_name: ImportedName::Named("PageLoad".to_string()),
                    local_name: "PageLoad".to_string(),
                    is_type_only: true,
                    is_type_only_star: false,
                    from_style: false,
                    span: oxc_span::Span::new(0, 40),
                    source_span: oxc_span::Span::default(),
                    statement_span: oxc_span::Span::default(),
                },
                target: ResolveResult::Unresolvable("./$types".to_string()),
            },
            ResolvedImport {
                info: ImportInfo {
                    source: "./$types.js".to_string(),
                    imported_name: ImportedName::Named("PageLoad".to_string()),
                    local_name: "PageLoad".to_string(),
                    is_type_only: true,
                    is_type_only_star: false,
                    from_style: false,
                    span: oxc_span::Span::new(50, 90),
                    source_span: oxc_span::Span::default(),
                    statement_span: oxc_span::Span::default(),
                },
                target: ResolveResult::Unresolvable("./$types.js".to_string()),
            },
            ResolvedImport {
                info: ImportInfo {
                    source: "./$types.ts".to_string(),
                    imported_name: ImportedName::Named("PageLoad".to_string()),
                    local_name: "PageLoad".to_string(),
                    is_type_only: true,
                    is_type_only_star: false,
                    from_style: false,
                    span: oxc_span::Span::new(100, 140),
                    source_span: oxc_span::Span::default(),
                    statement_span: oxc_span::Span::default(),
                },
                target: ResolveResult::Unresolvable("./$types.ts".to_string()),
            },
        ],
        resolved_dynamic_imports: vec![],
        resolved_dynamic_patterns: vec![],
        member_accesses: vec![].into(),
        semantic_facts: std::sync::Arc::default(),
        whole_object_uses: std::sync::Arc::default(),
        has_cjs_exports: false,
        has_angular_component_template_url: false,
        unused_import_bindings: FxHashSet::default(),
        type_referenced_import_bindings: vec![],
        value_referenced_import_bindings: vec![],
        namespace_object_aliases: vec![],
        exported_factory_returns: std::sync::Arc::default(),
        exported_factory_return_object_shapes: std::sync::Arc::default(),
        type_member_types: std::sync::Arc::default(),
        missing_export_targets: vec![],
        resolved_augmentations: Vec::new(),
        multiline_statement_spans: Box::default(),
    }];

    let config = test_config(PathBuf::from("/project"));
    let suppressions = SuppressionContext::empty();
    let line_offsets: LineOffsetsMap<'_> = FxHashMap::default();

    let unresolved = find_unresolved_imports(
        &resolved_modules,
        &config,
        &suppressions,
        &[],
        &["/$types"], // SvelteKit-style generated import
        &[],
        &[],
        &line_offsets,
    );

    assert!(
        unresolved.is_empty(),
        "imports matching generated_import_patterns should not be flagged as unresolved, found: {unresolved:?}"
    );
}

#[test]
fn unresolved_import_suppressed_by_generated_type_import_prefix() {
    let resolved_modules = vec![ResolvedModule {
        file_id: FileId(0),
        path: PathBuf::from("/project/app/root.tsx"),
        exports: vec![].into(),
        re_exports: vec![],
        resolved_imports: vec![
            ResolvedImport {
                info: ImportInfo {
                    source: "./+types/root".to_string(),
                    imported_name: ImportedName::Named("Route".to_string()),
                    local_name: "Route".to_string(),
                    is_type_only: true,
                    is_type_only_star: false,
                    from_style: false,
                    span: oxc_span::Span::new(0, 45),
                    source_span: oxc_span::Span::default(),
                    statement_span: oxc_span::Span::default(),
                },
                target: ResolveResult::Unresolvable("./+types/root".to_string()),
            },
            ResolvedImport {
                info: ImportInfo {
                    source: "./+types/runtime".to_string(),
                    imported_name: ImportedName::Named("runtimeValue".to_string()),
                    local_name: "runtimeValue".to_string(),
                    is_type_only: false,
                    is_type_only_star: false,
                    from_style: false,
                    span: oxc_span::Span::new(50, 100),
                    source_span: oxc_span::Span::default(),
                    statement_span: oxc_span::Span::default(),
                },
                target: ResolveResult::Unresolvable("./+types/runtime".to_string()),
            },
            ResolvedImport {
                info: ImportInfo {
                    source: "./not-types/root".to_string(),
                    imported_name: ImportedName::Named("Other".to_string()),
                    local_name: "Other".to_string(),
                    is_type_only: true,
                    is_type_only_star: false,
                    from_style: false,
                    span: oxc_span::Span::new(105, 150),
                    source_span: oxc_span::Span::default(),
                    statement_span: oxc_span::Span::default(),
                },
                target: ResolveResult::Unresolvable("./not-types/root".to_string()),
            },
        ],
        resolved_dynamic_imports: vec![],
        resolved_dynamic_patterns: vec![],
        member_accesses: vec![].into(),
        semantic_facts: std::sync::Arc::default(),
        whole_object_uses: std::sync::Arc::default(),
        has_cjs_exports: false,
        has_angular_component_template_url: false,
        unused_import_bindings: FxHashSet::default(),
        type_referenced_import_bindings: vec![],
        value_referenced_import_bindings: vec![],
        namespace_object_aliases: vec![],
        exported_factory_returns: std::sync::Arc::default(),
        exported_factory_return_object_shapes: std::sync::Arc::default(),
        type_member_types: std::sync::Arc::default(),
        missing_export_targets: vec![],
        resolved_augmentations: Vec::new(),
        multiline_statement_spans: Box::default(),
    }];

    let config = test_config(PathBuf::from("/project"));
    let suppressions = SuppressionContext::empty();
    let line_offsets: LineOffsetsMap<'_> = FxHashMap::default();

    let unresolved = find_unresolved_imports(
        &resolved_modules,
        &config,
        &suppressions,
        &[],
        &[],
        &["./+types/"],
        &[],
        &line_offsets,
    );

    let specifiers: Vec<&str> = unresolved
        .iter()
        .map(|import| import.specifier.as_str())
        .collect();

    assert_eq!(
        specifiers,
        vec!["./+types/runtime", "./not-types/root"],
        "only type-only imports under the generated prefix should be suppressed"
    );
}

#[test]
fn generated_type_import_prefix_is_plugin_gated() {
    let resolved_modules = vec![ResolvedModule {
        file_id: FileId(0),
        path: PathBuf::from("/project/app/root.tsx"),
        exports: vec![].into(),
        re_exports: vec![],
        resolved_imports: vec![ResolvedImport {
            info: ImportInfo {
                source: "./+types/root".to_string(),
                imported_name: ImportedName::Named("Route".to_string()),
                local_name: "Route".to_string(),
                is_type_only: true,
                is_type_only_star: false,
                from_style: false,
                span: oxc_span::Span::new(0, 45),
                source_span: oxc_span::Span::default(),
                statement_span: oxc_span::Span::default(),
            },
            target: ResolveResult::Unresolvable("./+types/root".to_string()),
        }],
        resolved_dynamic_imports: vec![],
        resolved_dynamic_patterns: vec![],
        member_accesses: vec![].into(),
        semantic_facts: std::sync::Arc::default(),
        whole_object_uses: std::sync::Arc::default(),
        has_cjs_exports: false,
        has_angular_component_template_url: false,
        unused_import_bindings: FxHashSet::default(),
        type_referenced_import_bindings: vec![],
        value_referenced_import_bindings: vec![],
        namespace_object_aliases: vec![],
        exported_factory_returns: std::sync::Arc::default(),
        exported_factory_return_object_shapes: std::sync::Arc::default(),
        type_member_types: std::sync::Arc::default(),
        missing_export_targets: vec![],
        resolved_augmentations: Vec::new(),
        multiline_statement_spans: Box::default(),
    }];

    let config = test_config(PathBuf::from("/project"));
    let suppressions = SuppressionContext::empty();
    let line_offsets: LineOffsetsMap<'_> = FxHashMap::default();

    let unresolved = find_unresolved_imports(
        &resolved_modules,
        &config,
        &suppressions,
        &[],
        &[],
        &[],
        &[],
        &line_offsets,
    );

    assert_eq!(unresolved.len(), 1);
    assert_eq!(unresolved[0].specifier, "./+types/root");
}

#[test]
fn unresolved_import_suppressed_by_inline_comment() {
    let resolved_modules = vec![ResolvedModule {
        file_id: FileId(0),
        path: PathBuf::from("/project/src/index.ts"),
        exports: vec![].into(),
        re_exports: vec![],
        resolved_imports: vec![ResolvedImport {
            info: ImportInfo {
                source: "./broken".to_string(),
                imported_name: ImportedName::Named("thing".to_string()),
                local_name: "thing".to_string(),
                is_type_only: false,
                is_type_only_star: false,
                from_style: false,
                span: oxc_span::Span::new(0, 20),
                source_span: oxc_span::Span::default(),
                statement_span: oxc_span::Span::default(),
            },
            target: ResolveResult::Unresolvable("./broken".to_string()),
        }],
        resolved_dynamic_imports: vec![],
        resolved_dynamic_patterns: vec![],
        member_accesses: vec![].into(),
        semantic_facts: std::sync::Arc::default(),
        whole_object_uses: std::sync::Arc::default(),
        has_cjs_exports: false,
        has_angular_component_template_url: false,
        unused_import_bindings: FxHashSet::default(),
        type_referenced_import_bindings: vec![],
        value_referenced_import_bindings: vec![],
        namespace_object_aliases: vec![],
        exported_factory_returns: std::sync::Arc::default(),
        exported_factory_return_object_shapes: std::sync::Arc::default(),
        type_member_types: std::sync::Arc::default(),
        missing_export_targets: vec![],
        resolved_augmentations: Vec::new(),
        multiline_statement_spans: Box::default(),
    }];

    let config = test_config(PathBuf::from("/project"));
    let supps = vec![Suppression::issue(
        1,
        0,
        suppress::IssueKind::UnresolvedImport,
    )];
    let mut supp_map: FxHashMap<FileId, &[Suppression]> = FxHashMap::default();
    supp_map.insert(FileId(0), &supps);
    let suppressions = SuppressionContext::from_map(supp_map);
    let line_offsets: LineOffsetsMap<'_> = FxHashMap::default();

    let unresolved = find_unresolved_imports(
        &resolved_modules,
        &config,
        &suppressions,
        &[],
        &[],
        &[],
        &[],
        &line_offsets,
    );

    assert!(
        unresolved.is_empty(),
        "suppressed unresolved import should not be reported"
    );
}

#[test]
fn unresolved_dynamic_import_suppressed_by_inline_comment() {
    let resolved_modules = vec![ResolvedModule {
        file_id: FileId(0),
        path: PathBuf::from("/project/src/index.ts"),
        exports: vec![].into(),
        re_exports: vec![],
        resolved_imports: vec![],
        resolved_dynamic_imports: vec![ResolvedImport {
            info: ImportInfo {
                source: "./broken-dynamic".to_string(),
                imported_name: ImportedName::SideEffect,
                local_name: String::new(),
                is_type_only: false,
                is_type_only_star: false,
                from_style: false,
                span: oxc_span::Span::new(14, 40),
                source_span: oxc_span::Span::default(),
                statement_span: oxc_span::Span::default(),
            },
            target: ResolveResult::Unresolvable("./broken-dynamic".to_string()),
        }],
        resolved_dynamic_patterns: vec![],
        member_accesses: vec![].into(),
        semantic_facts: std::sync::Arc::default(),
        whole_object_uses: std::sync::Arc::default(),
        has_cjs_exports: false,
        has_angular_component_template_url: false,
        unused_import_bindings: FxHashSet::default(),
        type_referenced_import_bindings: vec![],
        value_referenced_import_bindings: vec![],
        namespace_object_aliases: vec![],
        exported_factory_returns: std::sync::Arc::default(),
        exported_factory_return_object_shapes: std::sync::Arc::default(),
        type_member_types: std::sync::Arc::default(),
        missing_export_targets: vec![],
        resolved_augmentations: Vec::new(),
        multiline_statement_spans: Box::default(),
    }];

    let config = test_config(PathBuf::from("/project"));
    let supps = vec![Suppression::issue(
        2,
        1,
        suppress::IssueKind::UnresolvedImport,
    )];
    let mut supp_map: FxHashMap<FileId, &[Suppression]> = FxHashMap::default();
    supp_map.insert(FileId(0), &supps);
    let suppressions = SuppressionContext::from_map(supp_map);
    let offsets = vec![0, 12];
    let mut line_offsets: LineOffsetsMap<'_> = FxHashMap::default();
    line_offsets.insert(FileId(0), offsets.as_slice());

    let unresolved = find_unresolved_imports(
        &resolved_modules,
        &config,
        &suppressions,
        &[],
        &[],
        &[],
        &[],
        &line_offsets,
    );

    assert!(
        unresolved.is_empty(),
        "suppressed dynamic unresolved import should not be reported"
    );
}

#[test]
fn unresolved_import_file_level_suppression() {
    let resolved_modules = vec![ResolvedModule {
        file_id: FileId(0),
        path: PathBuf::from("/project/src/index.ts"),
        exports: vec![].into(),
        re_exports: vec![],
        resolved_imports: vec![ResolvedImport {
            info: ImportInfo {
                source: "./nonexistent".to_string(),
                imported_name: ImportedName::Named("x".to_string()),
                local_name: "x".to_string(),
                is_type_only: false,
                is_type_only_star: false,
                from_style: false,
                span: oxc_span::Span::new(0, 25),
                source_span: oxc_span::Span::default(),
                statement_span: oxc_span::Span::default(),
            },
            target: ResolveResult::Unresolvable("./nonexistent".to_string()),
        }],
        resolved_dynamic_imports: vec![],
        resolved_dynamic_patterns: vec![],
        member_accesses: vec![].into(),
        semantic_facts: std::sync::Arc::default(),
        whole_object_uses: std::sync::Arc::default(),
        has_cjs_exports: false,
        has_angular_component_template_url: false,
        unused_import_bindings: FxHashSet::default(),
        type_referenced_import_bindings: vec![],
        value_referenced_import_bindings: vec![],
        namespace_object_aliases: vec![],
        exported_factory_returns: std::sync::Arc::default(),
        exported_factory_return_object_shapes: std::sync::Arc::default(),
        type_member_types: std::sync::Arc::default(),
        missing_export_targets: vec![],
        resolved_augmentations: Vec::new(),
        multiline_statement_spans: Box::default(),
    }];

    let config = test_config(PathBuf::from("/project"));
    let supps = vec![Suppression::issue(
        0,
        1,
        suppress::IssueKind::UnresolvedImport,
    )];
    let mut supp_map: FxHashMap<FileId, &[Suppression]> = FxHashMap::default();
    supp_map.insert(FileId(0), &supps);
    let suppressions = SuppressionContext::from_map(supp_map);
    let line_offsets: LineOffsetsMap<'_> = FxHashMap::default();

    let unresolved = find_unresolved_imports(
        &resolved_modules,
        &config,
        &suppressions,
        &[],
        &[],
        &[],
        &[],
        &line_offsets,
    );

    assert!(
        unresolved.is_empty(),
        "file-level suppression should suppress all unresolved imports in the file"
    );
}

#[test]
fn resolved_import_not_reported_as_unresolved() {
    let resolved_modules = vec![ResolvedModule {
        file_id: FileId(0),
        path: PathBuf::from("/project/src/index.ts"),
        exports: vec![].into(),
        re_exports: vec![],
        resolved_imports: vec![
            ResolvedImport {
                info: ImportInfo {
                    source: "react".to_string(),
                    imported_name: ImportedName::Named("useState".to_string()),
                    local_name: "useState".to_string(),
                    is_type_only: false,
                    is_type_only_star: false,
                    from_style: false,
                    span: oxc_span::Span::new(0, 20),
                    source_span: oxc_span::Span::default(),
                    statement_span: oxc_span::Span::default(),
                },
                target: ResolveResult::NpmPackage("react".to_string()),
            },
            ResolvedImport {
                info: ImportInfo {
                    source: "./utils".to_string(),
                    imported_name: ImportedName::Named("helper".to_string()),
                    local_name: "helper".to_string(),
                    is_type_only: false,
                    is_type_only_star: false,
                    from_style: false,
                    span: oxc_span::Span::new(25, 50),
                    source_span: oxc_span::Span::default(),
                    statement_span: oxc_span::Span::default(),
                },
                target: ResolveResult::InternalModule(FileId(1)),
            },
        ],
        resolved_dynamic_imports: vec![],
        resolved_dynamic_patterns: vec![],
        member_accesses: vec![].into(),
        semantic_facts: std::sync::Arc::default(),
        whole_object_uses: std::sync::Arc::default(),
        has_cjs_exports: false,
        has_angular_component_template_url: false,
        unused_import_bindings: FxHashSet::default(),
        type_referenced_import_bindings: vec![],
        value_referenced_import_bindings: vec![],
        namespace_object_aliases: vec![],
        exported_factory_returns: std::sync::Arc::default(),
        exported_factory_return_object_shapes: std::sync::Arc::default(),
        type_member_types: std::sync::Arc::default(),
        missing_export_targets: vec![],
        resolved_augmentations: Vec::new(),
        multiline_statement_spans: Box::default(),
    }];

    let config = test_config(PathBuf::from("/project"));
    let suppressions = SuppressionContext::empty();
    let line_offsets: LineOffsetsMap<'_> = FxHashMap::default();

    let unresolved = find_unresolved_imports(
        &resolved_modules,
        &config,
        &suppressions,
        &[],
        &[],
        &[],
        &[],
        &line_offsets,
    );

    assert!(
        unresolved.is_empty(),
        "resolved imports should never appear as unresolved"
    );
}

#[test]
fn no_resolved_modules_produces_no_unresolved() {
    let resolved_modules: Vec<ResolvedModule> = vec![];
    let config = test_config(PathBuf::from("/project"));
    let suppressions = SuppressionContext::empty();
    let line_offsets: LineOffsetsMap<'_> = FxHashMap::default();

    let unresolved = find_unresolved_imports(
        &resolved_modules,
        &config,
        &suppressions,
        &[],
        &[],
        &[],
        &[],
        &line_offsets,
    );

    assert!(
        unresolved.is_empty(),
        "empty resolved_modules should produce no unresolved imports"
    );
}

#[test]
fn unresolved_import_not_suppressed_by_wrong_kind() {
    let resolved_modules = vec![ResolvedModule {
        file_id: FileId(0),
        path: PathBuf::from("/project/src/index.ts"),
        exports: vec![].into(),
        re_exports: vec![],
        resolved_imports: vec![ResolvedImport {
            info: ImportInfo {
                source: "./broken".to_string(),
                imported_name: ImportedName::Named("thing".to_string()),
                local_name: "thing".to_string(),
                is_type_only: false,
                is_type_only_star: false,
                from_style: false,
                span: oxc_span::Span::new(0, 20),
                source_span: oxc_span::Span::default(),
                statement_span: oxc_span::Span::default(),
            },
            target: ResolveResult::Unresolvable("./broken".to_string()),
        }],
        resolved_dynamic_imports: vec![],
        resolved_dynamic_patterns: vec![],
        member_accesses: vec![].into(),
        semantic_facts: std::sync::Arc::default(),
        whole_object_uses: std::sync::Arc::default(),
        has_cjs_exports: false,
        has_angular_component_template_url: false,
        unused_import_bindings: FxHashSet::default(),
        type_referenced_import_bindings: vec![],
        value_referenced_import_bindings: vec![],
        namespace_object_aliases: vec![],
        exported_factory_returns: std::sync::Arc::default(),
        exported_factory_return_object_shapes: std::sync::Arc::default(),
        type_member_types: std::sync::Arc::default(),
        missing_export_targets: vec![],
        resolved_augmentations: Vec::new(),
        multiline_statement_spans: Box::default(),
    }];

    let config = test_config(PathBuf::from("/project"));
    let supps = vec![Suppression::issue(1, 0, suppress::IssueKind::UnusedExport)];
    let mut supp_map: FxHashMap<FileId, &[Suppression]> = FxHashMap::default();
    supp_map.insert(FileId(0), &supps);
    let suppressions = SuppressionContext::from_map(supp_map);
    let line_offsets: LineOffsetsMap<'_> = FxHashMap::default();

    let unresolved = find_unresolved_imports(
        &resolved_modules,
        &config,
        &suppressions,
        &[],
        &[],
        &[],
        &[],
        &line_offsets,
    );

    assert_eq!(
        unresolved.len(),
        1,
        "suppression with wrong issue kind should not suppress unresolved import"
    );
}

/// A checked alias points at a known directory, so a missing target under it
/// reports although the Nuxt `#` virtual prefix matches. A workspace alias
/// counts only for the files of its workspace.
#[test]
fn checked_alias_prefix_overrides_virtual_prefix_in_its_scope() {
    let root = PathBuf::from("/project");
    let spec = "#layers/base/lib/missing";
    let resolved_modules = vec![
        module_with_unresolved(root.join("apps/web/pages/index.vue"), &[spec, "#imports"]),
        module_with_unresolved(root.join("apps/admin/pages/index.vue"), &[spec]),
    ];
    let checked = [crate::plugins::CheckedAliasPrefix {
        scope: "apps/web".to_string(),
        prefix: "#layers/base/".to_string(),
    }];
    let config = test_config(root.clone());
    let suppressions = SuppressionContext::empty();
    let line_offsets: LineOffsetsMap<'_> = FxHashMap::default();

    let unresolved: Vec<(PathBuf, String)> = find_unresolved_imports(
        &resolved_modules,
        &config,
        &suppressions,
        &["#"],
        &[],
        &[],
        &checked,
        &line_offsets,
    )
    .into_iter()
    .map(|import| (import.path, import.specifier))
    .collect();

    assert_eq!(
        unresolved,
        vec![(root.join("apps/web/pages/index.vue"), spec.to_string())]
    );
}

fn module_with_unresolved(path: PathBuf, specifiers: &[&str]) -> ResolvedModule {
    ResolvedModule {
        file_id: FileId(0),
        path,
        exports: vec![].into(),
        re_exports: vec![],
        resolved_imports: specifiers
            .iter()
            .map(|specifier| unresolved_import(specifier))
            .collect(),
        resolved_dynamic_imports: vec![],
        resolved_dynamic_patterns: vec![],
        member_accesses: vec![].into(),
        semantic_facts: std::sync::Arc::default(),
        whole_object_uses: std::sync::Arc::default(),
        has_cjs_exports: false,
        has_angular_component_template_url: false,
        unused_import_bindings: FxHashSet::default(),
        type_referenced_import_bindings: vec![],
        value_referenced_import_bindings: vec![],
        namespace_object_aliases: vec![],
        exported_factory_returns: std::sync::Arc::default(),
        exported_factory_return_object_shapes: std::sync::Arc::default(),
        type_member_types: std::sync::Arc::default(),
        missing_export_targets: vec![],
        resolved_augmentations: Vec::new(),
        multiline_statement_spans: Box::default(),
    }
}

fn write_file(path: &Path, content: &str) {
    std::fs::create_dir_all(path.parent().expect("file has a parent")).expect("create parent dir");
    std::fs::write(path, content).expect("write file");
}

fn unresolved_specifiers(root: &Path, importer: &str, specifiers: &[&str]) -> Vec<String> {
    let resolved_modules = vec![module_with_unresolved(root.join(importer), specifiers)];
    let config = test_config(root.to_path_buf());
    let suppressions = SuppressionContext::empty();
    let line_offsets: LineOffsetsMap<'_> = FxHashMap::default();
    find_unresolved_imports(
        &resolved_modules,
        &config,
        &suppressions,
        &[],
        &[],
        &[],
        &[],
        &line_offsets,
    )
    .into_iter()
    .map(|import| import.specifier)
    .collect()
}

/// A temporary project root inside a git repository, with canonical paths so
/// the module paths share a prefix with the resolved root.
fn git_project() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("create temp dir");
    let root = dir.path().canonicalize().expect("canonical temp dir");
    std::fs::create_dir_all(root.join(".git/info")).expect("create .git dir");
    write_file(&root.join("src/index.ts"), "");
    (dir, root)
}

#[test]
fn missing_target_below_gitignored_dir_is_not_unresolved() {
    let (_dir, root) = git_project();
    write_file(&root.join(".gitignore"), "dist/\nbuild/\n");
    write_file(&root.join("build/present.js"), "");

    let unresolved = unresolved_specifiers(
        &root,
        "src/index.ts",
        &["../dist/out.js", "./missing", "../build/present.js"],
    );

    assert_eq!(
        unresolved,
        vec!["./missing", "../build/present.js"],
        "only a missing target below an ignored dir is silenced; a present \
         ignored file and a missing file that no rule ignores stay reported"
    );
}

#[test]
fn nested_gitignore_rules_apply_below_their_dir() {
    let (_dir, root) = git_project();
    write_file(&root.join("lib/.gitignore"), "generated/\n");
    write_file(&root.join("lib/helper.ts"), "");

    let from_lib = unresolved_specifiers(&root, "lib/helper.ts", &["./generated/client"]);
    let from_src = unresolved_specifiers(
        &root,
        "src/index.ts",
        &["../lib/generated/client", "./generated/client"],
    );

    assert!(
        from_lib.is_empty(),
        "nested rule ignores lib/generated: {from_lib:?}"
    );
    assert_eq!(
        from_src,
        vec!["./generated/client"],
        "the rule of lib/.gitignore does not apply to src/generated"
    );
}

#[test]
fn deeper_ignore_file_overrides_a_parent_rule() {
    let (_dir, root) = git_project();
    write_file(&root.join(".gitignore"), "*.gen.ts\n");
    write_file(&root.join("src/.gitignore"), "!keep.gen.ts\n");

    let unresolved =
        unresolved_specifiers(&root, "src/index.ts", &["./keep.gen.ts", "./other.gen.ts"]);

    assert_eq!(unresolved, vec!["./keep.gen.ts"]);
}

#[test]
fn git_info_exclude_rules_apply() {
    let (_dir, root) = git_project();
    write_file(&root.join(".git/info/exclude"), "out/\n");

    let unresolved = unresolved_specifiers(&root, "src/index.ts", &["../out/x.js", "./y"]);

    assert_eq!(unresolved, vec!["./y"]);
}

#[test]
fn gitignore_rules_do_not_apply_without_a_git_repository() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let root = dir.path().canonicalize().expect("canonical temp dir");
    write_file(&root.join(".gitignore"), "dist/\n");
    write_file(&root.join("src/index.ts"), "");

    let unresolved = unresolved_specifiers(&root, "src/index.ts", &["../dist/out.js"]);

    assert_eq!(unresolved, vec!["../dist/out.js"]);
}

/// A generator writes `keys.generated.ts`, and the ignore rule names that
/// file. The import leaves out the extension, as the resolver allows.
#[test]
fn extensionless_import_of_a_gitignored_generated_file_is_not_unresolved() {
    let (_dir, root) = git_project();
    write_file(&root.join(".gitignore"), "src/keys.generated.ts\n");

    let unresolved = unresolved_specifiers(
        &root,
        "src/index.ts",
        &["./keys.generated", "./keys.missing"],
    );

    assert_eq!(unresolved, vec!["./keys.missing"]);
}

/// An ignored directory index (`./generated` for `generated/index.ts`) and a
/// `.js` specifier of an ignored `.ts` file name the same generated files.
#[test]
fn index_and_js_specifiers_of_gitignored_generated_files_are_not_unresolved() {
    let (_dir, root) = git_project();
    write_file(
        &root.join(".gitignore"),
        "src/client/index.ts\nsrc/*.gen.ts\n",
    );

    let unresolved = unresolved_specifiers(
        &root,
        "src/index.ts",
        &["./client", "./api.gen.js", "./api.gen.css"],
    );

    assert_eq!(unresolved, vec!["./api.gen.css"]);
}

/// A rule that ignores every file with an extension, or every index file,
/// does not name the file of one import. A typo stays reported.
#[test]
fn broad_extension_or_index_rules_do_not_hide_a_missing_import() {
    let (_dir, root) = git_project();
    write_file(
        &root.join(".gitignore"),
        "*.js\n*.d.ts\nindex.ts\nsrc/*.mjs\n",
    );

    let unresolved = unresolved_specifiers(&root, "src/index.ts", &["./typo-helper", "./nodir"]);

    assert_eq!(unresolved, vec!["./typo-helper", "./nodir"]);
}

#[test]
fn provided_dependency_rules_suppress_unresolved_imports_for_matching_files_only() {
    let resolved_modules = vec![
        ResolvedModule {
            file_id: FileId(0),
            path: PathBuf::from("/project/apps/storybook/.storybook/manager.ts"),
            resolved_imports: vec![
                unresolved_import("storybook/manager-api"),
                unresolved_import("storybook/theming"),
                unresolved_import("./missing-theme"),
            ],
            ..Default::default()
        },
        ResolvedModule {
            file_id: FileId(1),
            path: PathBuf::from("/project/src/app.ts"),
            resolved_imports: vec![
                unresolved_import("storybook/manager-api"),
                unresolved_import("./missing-app-helper"),
            ],
            ..Default::default()
        },
    ];

    let config = test_config(PathBuf::from("/project"));
    let suppressions = SuppressionContext::empty();
    let line_offsets: LineOffsetsMap<'_> = FxHashMap::default();
    let provided = vec![ProvidedDependencyRule::new(
        "**/.storybook/**",
        std::iter::empty::<&str>(),
        ["storybook/"],
    )];

    let unresolved = find_unresolved_imports_with_provided_deps(
        &resolved_modules,
        &config,
        &suppressions,
        &[],
        &[],
        &[],
        &[],
        &provided,
        &line_offsets,
    );

    let pairs: Vec<(String, String)> = unresolved
        .into_iter()
        .map(|u| {
            let rel = u
                .path
                .strip_prefix("/project")
                .unwrap_or(&u.path)
                .to_string_lossy()
                .replace('\\', "/");
            (rel, u.specifier)
        })
        .collect();

    assert_eq!(
        pairs,
        vec![
            (
                "apps/storybook/.storybook/manager.ts".to_string(),
                "./missing-theme".to_string()
            ),
            (
                "src/app.ts".to_string(),
                "storybook/manager-api".to_string()
            ),
            ("src/app.ts".to_string(), "./missing-app-helper".to_string()),
        ]
    );
}
