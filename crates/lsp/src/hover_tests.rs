use super::*;
use std::path::PathBuf;

use fallow_api::editor_duplicates::{CloneGroup, CloneInstance, DuplicationStats};
use fallow_api::editor_extract::MemberKind;
use fallow_api::editor_results::{
    ExportUsage, ReactComponentIntel, ReactHookSummary, ReactPropDrill, ReactPropIntel,
    ReferenceLocation, SecuritySeverity, UnresolvedImport, UnresolvedImportFinding,
    UnusedClassMemberFinding, UnusedEnumMemberFinding, UnusedExport, UnusedExportFinding,
    UnusedFile, UnusedFileFinding, UnusedMember, UnusedStoreMemberFinding, UnusedTypeFinding,
};

/// Extract the markdown text from a Hover's contents.
///
/// Panicking on an unexpected variant is acceptable in tests, but we use
/// a descriptive assertion so the failure message is clearer than a bare
/// `panic!`.
fn markup_value(hover: &Hover) -> &str {
    match &hover.contents {
        HoverContents::Markup(m) => {
            assert_eq!(m.kind, MarkupKind::Markdown);
            &m.value
        }
        other => {
            panic!("Expected HoverContents::Markup, got {other:?}");
        }
    }
}

fn test_root() -> PathBuf {
    if cfg!(windows) {
        PathBuf::from("C:\\project")
    } else {
        PathBuf::from("/project")
    }
}

/// One finding per named-anchor kind, each in its own file, at 1-based
/// line 3 and column 4. The Lit component checks the custom-element text.
fn named_anchor_results(root: &Path) -> AnalysisResults {
    use fallow_api::editor_results as r;
    let mut results = AnalysisResults::default();
    for (file, name, framework) in [
        ("Card.vue", "Card", "vue"),
        ("card-element.ts", "my-card", "lit"),
    ] {
        results
            .unrendered_components
            .push(r::UnrenderedComponentFinding::with_actions(
                r::UnrenderedComponent {
                    path: root.join(file),
                    component_name: name.to_string(),
                    framework: framework.to_string(),
                    reachable_via: None,
                    line: 3,
                    col: 4,
                },
            ));
    }
    results
        .unused_component_props
        .push(r::UnusedComponentPropFinding::with_actions(
            r::UnusedComponentProp {
                path: root.join("Prop.vue"),
                component_name: "Prop".to_string(),
                prop_name: "size".to_string(),
                line: 3,
                col: 4,
            },
        ));
    results
        .unused_component_emits
        .push(r::UnusedComponentEmitFinding::with_actions(
            r::UnusedComponentEmit {
                path: root.join("Emit.vue"),
                component_name: "Emit".to_string(),
                emit_name: "change".to_string(),
                line: 3,
                col: 4,
            },
        ));
    results
        .unused_component_inputs
        .push(r::UnusedComponentInputFinding::with_actions(
            r::UnusedComponentInput {
                path: root.join("input.component.ts"),
                component_name: "InputComponent".to_string(),
                input_name: "label".to_string(),
                line: 3,
                col: 4,
            },
        ));
    results
        .unused_component_outputs
        .push(r::UnusedComponentOutputFinding::with_actions(
            r::UnusedComponentOutput {
                path: root.join("output.component.ts"),
                component_name: "OutputComponent".to_string(),
                output_name: "closed".to_string(),
                line: 3,
                col: 4,
            },
        ));
    results
        .unused_svelte_events
        .push(r::UnusedSvelteEventFinding::with_actions(
            r::UnusedSvelteEvent {
                path: root.join("Child.svelte"),
                component_name: "Child".to_string(),
                event_name: "dead".to_string(),
                line: 3,
                col: 4,
            },
        ));
    results
        .unused_server_actions
        .push(r::UnusedServerActionFinding::with_actions(
            r::UnusedServerAction {
                path: root.join("app/actions.ts"),
                action_name: "createUser".to_string(),
                line: 3,
                col: 4,
            },
        ));
    results
        .unused_load_data_keys
        .push(r::UnusedLoadDataKeyFinding::with_actions(
            r::UnusedLoadDataKey {
                path: root.join("src/routes/+page.server.ts"),
                key_name: "posts".to_string(),
                line: 3,
                col: 4,
                route_dir: None,
            },
        ));
    results
}

#[test]
#[expect(
    clippy::cast_possible_truncation,
    reason = "test string lengths are trivially small"
)]
fn named_anchor_hovers_keep_exact_markdown_and_range() {
    let root = test_root();
    let results = named_anchor_results(&root);
    let duplication = DuplicationReport::default();
    let cases = [
        (
            "Card.vue",
            "Card",
            "**fallow**: Component `Card` is reachable but rendered nowhere in this project.",
        ),
        (
            "card-element.ts",
            "my-card",
            "**fallow**: Custom element `<my-card>` is registered but rendered in no template.",
        ),
        (
            "Prop.vue",
            "size",
            "**fallow**: Prop `size` is declared but referenced nowhere in this component.",
        ),
        (
            "Emit.vue",
            "change",
            "**fallow**: Emit `change` is declared but emitted nowhere in this component.",
        ),
        (
            "input.component.ts",
            "label",
            "**fallow**: Input `label` is declared but read nowhere in this component.",
        ),
        (
            "output.component.ts",
            "closed",
            "**fallow**: Output `closed` is declared but emitted nowhere in this component.",
        ),
        (
            "Child.svelte",
            "dead",
            "**fallow**: Event `dead` is dispatched but listened to nowhere in this project.",
        ),
        (
            "app/actions.ts",
            "createUser",
            "**fallow**: Server action `createUser` is exported from a \"use server\" file but no code in this project references it.",
        ),
        (
            "src/routes/+page.server.ts",
            "posts",
            "**fallow**: Route data return key `posts` is read by no consumer (no data.<key>, page.data.<key> or useLoaderData() read).",
        ),
    ];
    for (file, name, expected) in cases {
        let path = root.join(file);
        let end = 4 + name.len() as u32;
        let hover = build_hover_for_test(
            &results,
            &duplication,
            &path,
            Position {
                line: 2,
                character: end - 1,
            },
        )
        .unwrap_or_else(|| panic!("hover for {file}"));
        assert_eq!(markup_value(&hover), expected, "{file}");
        assert_eq!(hover.range, Some(span_range(2, 4, end)), "{file}");
        for character in [3, end] {
            assert!(
                build_hover_for_test(
                    &results,
                    &duplication,
                    &path,
                    Position { line: 2, character }
                )
                .is_none(),
                "{file} column {character} is outside the anchor"
            );
        }
    }
}

#[test]
fn no_hover_for_clean_file() {
    let root = test_root();
    let path = root.join("src/clean.ts");
    let results = AnalysisResults::default();
    let duplication = DuplicationReport::default();
    let pos = Position {
        line: 5,
        character: 0,
    };

    let hover = build_hover_for_test(&results, &duplication, &path, pos);
    assert!(hover.is_none());
}

#[test]
fn hover_on_unused_file() {
    let root = test_root();
    let path = root.join("src/dead.ts");
    let mut results = AnalysisResults::default();
    results
        .unused_files
        .push(UnusedFileFinding::with_actions(UnusedFile {
            path: path.clone(),
        }));
    let duplication = DuplicationReport::default();
    let pos = Position {
        line: 10,
        character: 0,
    };

    let hover = build_hover_for_test(&results, &duplication, &path, pos).unwrap();
    let value = markup_value(&hover);
    assert!(value.contains("not imported"));
    assert!(value.contains("entry point"));
}

#[test]
#[expect(
    clippy::cast_possible_truncation,
    reason = "test string lengths are trivially small"
)]
fn hover_on_unused_export() {
    let root = test_root();
    let path = root.join("src/utils.ts");
    let mut results = AnalysisResults::default();
    results
        .unused_exports
        .push(UnusedExportFinding::with_actions(UnusedExport {
            path: path.clone(),
            export_name: "helper".to_string(),
            is_type_only: false,
            line: 5,
            col: 7,
            span_start: 40,
            is_re_export: false,
            deprecated: false,
            deprecated_reason: None,
        }));
    let duplication = DuplicationReport::default();
    let pos = Position {
        line: 4, // 0-based
        character: 10,
    };

    let hover = build_hover_for_test(&results, &duplication, &path, pos).unwrap();
    let value = markup_value(&hover);
    assert!(value.contains("helper"));
    assert!(value.contains("not imported"));
    let range = hover.range.unwrap();
    assert_eq!(range.start.line, 4);
    assert_eq!(range.start.character, 7);
    assert_eq!(range.end.character, 7 + "helper".len() as u32);
}

#[test]
fn hover_on_unused_export_uses_utf16_columns() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path();
    let path = root.join("src/non_ascii.ts");
    std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    let source = "const emoji = \"🎉\"; export const helper = 1;\n";
    std::fs::write(&path, source).expect("write fixture");
    let byte_col = source.find("helper").expect("helper") as u32;
    let utf16_col = source[..byte_col as usize].encode_utf16().count() as u32;
    let mut results = AnalysisResults::default();
    results
        .unused_exports
        .push(UnusedExportFinding::with_actions(UnusedExport {
            path: path.clone(),
            export_name: "helper".to_string(),
            is_type_only: false,
            line: 1,
            col: byte_col,
            span_start: byte_col,
            is_re_export: false,
            deprecated: false,
            deprecated_reason: None,
        }));
    let duplication = DuplicationReport::default();
    let pos = Position {
        line: 0,
        character: utf16_col,
    };

    let hover = build_hover_for_test(&results, &duplication, &path, pos).unwrap();
    let range = hover.range.expect("range");
    assert_eq!(range.start.character, utf16_col);
    assert_eq!(
        range.end.character,
        utf16_col + "helper".encode_utf16().count() as u32
    );
}

#[test]
fn hover_on_unused_type() {
    let root = test_root();
    let path = root.join("src/types.ts");
    let mut results = AnalysisResults::default();
    results
        .unused_types
        .push(UnusedTypeFinding::with_actions(UnusedExport {
            path: path.clone(),
            export_name: "MyType".to_string(),
            is_type_only: true,
            line: 3,
            col: 0,
            span_start: 20,
            is_re_export: false,
            deprecated: false,
            deprecated_reason: None,
        }));
    let duplication = DuplicationReport::default();
    let pos = Position {
        line: 2, // 0-based
        character: 3,
    };

    let hover = build_hover_for_test(&results, &duplication, &path, pos).unwrap();
    let value = markup_value(&hover);
    assert!(value.contains("Type export"));
    assert!(value.contains("MyType"));
}

#[test]
fn hover_on_used_export_with_references() {
    let root = test_root();
    let path = root.join("src/utils.ts");
    let mut results = AnalysisResults::default();
    results.export_usages.push(ExportUsage {
        path: path.clone(),
        export_name: "format".to_string(),
        line: 10,
        col: 7,
        reference_count: 2,
        reference_locations: vec![
            ReferenceLocation {
                path: root.join("src/app.ts"),
                line: 3,
                col: 10,
            },
            ReferenceLocation {
                path: root.join("src/main.ts"),
                line: 8,
                col: 0,
            },
        ],
    });
    let duplication = DuplicationReport::default();
    let pos = Position {
        line: 9, // 0-based
        character: 10,
    };

    let hover = build_hover_for_test(&results, &duplication, &path, pos).unwrap();
    let value = markup_value(&hover);
    assert!(value.contains("format"));
    assert!(value.contains("is imported by 2 files"));
    assert!(value.contains("app.ts"));
    assert!(value.contains("main.ts"));
}

#[test]
fn hover_on_used_export_single_reference() {
    let root = test_root();
    let path = root.join("src/utils.ts");
    let mut results = AnalysisResults::default();
    results.export_usages.push(ExportUsage {
        path: path.clone(),
        export_name: "helper".to_string(),
        line: 5,
        col: 0,
        reference_count: 1,
        reference_locations: vec![ReferenceLocation {
            path: root.join("src/app.ts"),
            line: 1,
            col: 0,
        }],
    });
    let duplication = DuplicationReport::default();
    let pos = Position {
        line: 4,
        character: 0,
    };

    let hover = build_hover_for_test(&results, &duplication, &path, pos).unwrap();
    let value = markup_value(&hover);
    assert!(value.contains("is imported by 1 file"));
    assert!(!value.contains("1 files"));
}

#[test]
fn hover_on_used_export_zero_refs_skipped() {
    let root = test_root();
    let path = root.join("src/utils.ts");
    let mut results = AnalysisResults::default();
    results.export_usages.push(ExportUsage {
        path: path.clone(),
        export_name: "unused".to_string(),
        line: 5,
        col: 0,
        reference_count: 0,
        reference_locations: vec![],
    });
    let duplication = DuplicationReport::default();
    let pos = Position {
        line: 4,
        character: 0,
    };

    let hover = build_hover_for_test(&results, &duplication, &path, pos);
    assert!(hover.is_none());
}

#[test]
fn hover_on_unused_enum_member() {
    let root = test_root();
    let path = root.join("src/enums.ts");
    let mut results = AnalysisResults::default();
    results
        .unused_enum_members
        .push(UnusedEnumMemberFinding::with_actions(UnusedMember {
            path: path.clone(),
            parent_name: "Color".to_string(),
            member_name: "Blue".to_string(),
            kind: MemberKind::EnumMember,
            line: 4,
            col: 2,
        }));
    let duplication = DuplicationReport::default();
    let pos = Position {
        line: 3,
        character: 5,
    };

    let hover = build_hover_for_test(&results, &duplication, &path, pos).unwrap();
    let value = markup_value(&hover);
    assert!(value.contains("Color.Blue"));
    assert!(value.contains("never used"));
}

#[test]
fn hover_on_unused_class_member() {
    let root = test_root();
    let path = root.join("src/service.ts");
    let mut results = AnalysisResults::default();
    results
        .unused_class_members
        .push(UnusedClassMemberFinding::with_actions(UnusedMember {
            path: path.clone(),
            parent_name: "UserService".to_string(),
            member_name: "reset".to_string(),
            kind: MemberKind::ClassMethod,
            line: 20,
            col: 4,
        }));
    let duplication = DuplicationReport::default();
    let pos = Position {
        line: 19,
        character: 6,
    };

    let hover = build_hover_for_test(&results, &duplication, &path, pos).unwrap();
    let value = markup_value(&hover);
    assert!(value.contains("UserService.reset"));
    assert!(value.contains("Class member"));
}

#[test]
fn hover_on_unused_store_member() {
    let root = test_root();
    let path = root.join("src/store.ts");
    let mut results = AnalysisResults::default();
    results
        .unused_store_members
        .push(UnusedStoreMemberFinding::with_actions(UnusedMember {
            path: path.clone(),
            parent_name: "useStore".to_string(),
            member_name: "reset".to_string(),
            kind: MemberKind::StoreMember,
            line: 20,
            col: 4,
        }));
    let duplication = DuplicationReport::default();
    let pos = Position {
        line: 19,
        character: 6,
    };

    let hover = build_hover_for_test(&results, &duplication, &path, pos).unwrap();
    let value = markup_value(&hover);
    assert!(value.contains("useStore.reset"));
    assert!(value.contains("Store member"));
}

#[test]
fn hover_on_unresolved_import() {
    let root = test_root();
    let path = root.join("src/app.ts");
    let mut results = AnalysisResults::default();
    results
        .unresolved_imports
        .push(UnresolvedImportFinding::with_actions(UnresolvedImport {
            path: path.clone(),
            specifier: "./missing-module".to_string(),
            line: 3,
            col: 0,
            specifier_col: 20,
        }));
    let duplication = DuplicationReport::default();
    let pos = Position {
        line: 2,
        character: 25, // inside the specifier range [20, 38)
    };

    let hover = build_hover_for_test(&results, &duplication, &path, pos).unwrap();
    let value = markup_value(&hover);
    assert!(value.contains("./missing-module"));
    assert!(value.contains("Cannot resolve"));
}

#[test]
fn hover_on_duplication() {
    let root = test_root();
    let path_a = root.join("src/a.ts");
    let path_b = root.join("src/b.ts");
    let results = AnalysisResults::default();
    let duplication = DuplicationReport {
        clone_groups: vec![CloneGroup {
            instances: vec![
                CloneInstance {
                    is_symlink: false,
                    file: path_a.clone(),
                    start_line: 10,
                    end_line: 15,
                    start_col: 0,
                    end_col: 20,
                    fragment: "duplicated code".to_string(),
                    added: None,
                },
                CloneInstance {
                    is_symlink: false,
                    file: path_b,
                    start_line: 20,
                    end_line: 25,
                    start_col: 4,
                    end_col: 24,
                    fragment: "duplicated code".to_string(),
                    added: None,
                },
            ],
            token_count: 50,
            line_count: 6,
            similarity: None,
            location: fallow_types::duplicates::CloneLocation::Source,
        }],
        clone_families: vec![],
        mirrored_directories: vec![],
        range_marker_problems: Vec::new(),
        stale_suppressions: Vec::new(),
        stats: DuplicationStats {
            total_files: 2,
            files_with_clones: 2,
            total_lines: 100,
            duplicated_lines: 12,
            total_tokens: 500,
            duplicated_tokens: 100,
            clone_groups: 1,
            clone_families: 0,
            clone_instances: 2,
            duplication_percentage: 12.0,
            clone_groups_below_min_occurrences: 0,
            clone_groups_below_test_minimum: 0,
            clone_groups_ignored: 0,
            near_candidates_skipped: 0,
        },
    };

    let pos = Position {
        line: 11, // Between lines 9 (0-based 10-1) and 14 (15-1)
        character: 5,
    };

    let hover = build_hover_for_test(&results, &duplication, &path_a, pos).unwrap();
    let value = markup_value(&hover);
    assert!(value.contains("6 lines"));
    assert!(value.contains("50 tokens"));
    assert!(value.contains("1 other instance"));
    assert!(value.contains("b.ts"));

    let range = hover.range.unwrap();
    assert_eq!(range.start.line, 9); // 10 - 1
    assert_eq!(range.end.line, 14); // 15 - 1
}

#[test]
fn hover_outside_duplication_range_returns_none() {
    let root = test_root();
    let path = root.join("src/a.ts");
    let results = AnalysisResults::default();
    let duplication = DuplicationReport {
        clone_groups: vec![CloneGroup {
            instances: vec![CloneInstance {
                is_symlink: false,
                file: path.clone(),
                start_line: 10,
                end_line: 15,
                start_col: 0,
                end_col: 20,
                fragment: "code".to_string(),
                added: None,
            }],
            token_count: 30,
            line_count: 6,
            similarity: None,
            location: fallow_types::duplicates::CloneLocation::Source,
        }],
        clone_families: vec![],
        mirrored_directories: vec![],
        range_marker_problems: Vec::new(),
        stale_suppressions: Vec::new(),
        stats: DuplicationStats {
            total_files: 1,
            files_with_clones: 1,
            total_lines: 50,
            duplicated_lines: 6,
            total_tokens: 200,
            duplicated_tokens: 30,
            clone_groups: 1,
            clone_families: 0,
            clone_instances: 1,
            duplication_percentage: 12.0,
            clone_groups_below_min_occurrences: 0,
            clone_groups_below_test_minimum: 0,
            clone_groups_ignored: 0,
            near_candidates_skipped: 0,
        },
    };

    let pos = Position {
        line: 5,
        character: 0,
    };
    let hover = build_hover_for_test(&results, &duplication, &path, pos);
    assert!(hover.is_none());

    let pos = Position {
        line: 20,
        character: 0,
    };
    let hover = build_hover_for_test(&results, &duplication, &path, pos);
    assert!(hover.is_none());
}

#[test]
fn unused_file_takes_priority_over_export_info() {
    let root = test_root();
    let path = root.join("src/dead.ts");
    let mut results = AnalysisResults::default();
    results
        .unused_files
        .push(UnusedFileFinding::with_actions(UnusedFile {
            path: path.clone(),
        }));
    results.export_usages.push(ExportUsage {
        path: path.clone(),
        export_name: "foo".to_string(),
        line: 5,
        col: 0,
        reference_count: 3,
        reference_locations: vec![],
    });
    let duplication = DuplicationReport::default();
    let pos = Position {
        line: 4,
        character: 0,
    };

    let hover = build_hover_for_test(&results, &duplication, &path, pos).unwrap();
    let value = markup_value(&hover);
    assert!(value.contains("not imported"));
    assert!(value.contains("entry point"));
}

#[test]
fn hover_on_wrong_line_returns_none() {
    let root = test_root();
    let path = root.join("src/utils.ts");
    let mut results = AnalysisResults::default();
    results
        .unused_exports
        .push(UnusedExportFinding::with_actions(UnusedExport {
            path: path.clone(),
            export_name: "helper".to_string(),
            is_type_only: false,
            line: 5,
            col: 0,
            span_start: 0,
            is_re_export: false,
            deprecated: false,
            deprecated_reason: None,
        }));
    let duplication = DuplicationReport::default();

    let pos = Position {
        line: 10,
        character: 0,
    };
    let hover = build_hover_for_test(&results, &duplication, &path, pos);
    assert!(hover.is_none());
}

#[test]
fn hover_on_wrong_column_returns_none() {
    let root = test_root();
    let path = root.join("src/utils.ts");
    let mut results = AnalysisResults::default();
    results
        .unused_exports
        .push(UnusedExportFinding::with_actions(UnusedExport {
            path: path.clone(),
            export_name: "helper".to_string(),
            is_type_only: false,
            line: 5,
            col: 7,
            span_start: 0,
            is_re_export: false,
            deprecated: false,
            deprecated_reason: None,
        }));
    let duplication = DuplicationReport::default();

    let pos = Position {
        line: 4,
        character: 20,
    };
    let hover = build_hover_for_test(&results, &duplication, &path, pos);
    assert!(hover.is_none());

    let pos = Position {
        line: 4,
        character: 3,
    };
    let hover = build_hover_for_test(&results, &duplication, &path, pos);
    assert!(hover.is_none());
}

#[test]
fn hover_duplication_multiple_instances() {
    let root = test_root();
    let path_a = root.join("src/a.ts");
    let path_b = root.join("src/b.ts");
    let path_c = root.join("src/c.ts");
    let results = AnalysisResults::default();
    let duplication = DuplicationReport {
        clone_groups: vec![CloneGroup {
            instances: vec![
                CloneInstance {
                    is_symlink: false,
                    file: path_a.clone(),
                    start_line: 1,
                    end_line: 5,
                    start_col: 0,
                    end_col: 10,
                    fragment: "code".to_string(),
                    added: None,
                },
                CloneInstance {
                    is_symlink: false,
                    file: path_b,
                    start_line: 10,
                    end_line: 14,
                    start_col: 0,
                    end_col: 10,
                    fragment: "code".to_string(),
                    added: None,
                },
                CloneInstance {
                    is_symlink: false,
                    file: path_c,
                    start_line: 20,
                    end_line: 24,
                    start_col: 0,
                    end_col: 10,
                    fragment: "code".to_string(),
                    added: None,
                },
            ],
            token_count: 30,
            line_count: 5,
            similarity: None,
            location: fallow_types::duplicates::CloneLocation::Source,
        }],
        clone_families: vec![],
        mirrored_directories: vec![],
        range_marker_problems: Vec::new(),
        stale_suppressions: Vec::new(),
        stats: DuplicationStats {
            total_files: 3,
            files_with_clones: 3,
            total_lines: 100,
            duplicated_lines: 15,
            total_tokens: 500,
            duplicated_tokens: 90,
            clone_groups: 1,
            clone_families: 0,
            clone_instances: 3,
            duplication_percentage: 15.0,
            clone_groups_below_min_occurrences: 0,
            clone_groups_below_test_minimum: 0,
            clone_groups_ignored: 0,
            near_candidates_skipped: 0,
        },
    };

    let pos = Position {
        line: 2,
        character: 0,
    };
    let hover = build_hover_for_test(&results, &duplication, &path_a, pos).unwrap();
    let value = markup_value(&hover);
    assert!(value.contains("2 other instances"));
    assert!(value.contains("b.ts"));
    assert!(value.contains("c.ts"));
}

#[test]
fn hover_on_used_export_no_locations_shows_period() {
    let root = test_root();
    let path = root.join("src/utils.ts");
    let mut results = AnalysisResults::default();
    results.export_usages.push(ExportUsage {
        path: path.clone(),
        export_name: "helper".to_string(),
        line: 5,
        col: 0,
        reference_count: 3,
        reference_locations: vec![], // no location details
    });
    let duplication = DuplicationReport::default();
    let pos = Position {
        line: 4,
        character: 0,
    };

    let hover = build_hover_for_test(&results, &duplication, &path, pos).unwrap();
    let value = markup_value(&hover);
    assert!(
        value.ends_with('.'),
        "Expected message to end with period, got: {value}",
    );
    assert!(value.contains("3 files"));
    assert!(!value.contains('\n'));
}

#[test]
fn hover_on_used_export_truncates_at_10_references() {
    let root = test_root();
    let path = root.join("src/popular.ts");
    let mut results = AnalysisResults::default();

    let locations: Vec<ReferenceLocation> = (1..=15)
        .map(|i| ReferenceLocation {
            path: root.join(format!("src/file{i}.ts")),
            line: i,
            col: 0,
        })
        .collect();

    results.export_usages.push(ExportUsage {
        path: path.clone(),
        export_name: "popular".to_string(),
        line: 1,
        col: 0,
        reference_count: 15,
        reference_locations: locations,
    });
    let duplication = DuplicationReport::default();
    let pos = Position {
        line: 0,
        character: 3,
    };

    let hover = build_hover_for_test(&results, &duplication, &path, pos).unwrap();
    let value = markup_value(&hover);
    assert!(value.contains("15 files"));
    for i in 1..=10 {
        assert!(
            value.contains(&format!("file{i}.ts")),
            "Expected file{i}.ts in hover, got: {value}",
        );
    }
    assert!(!value.contains("file11.ts"));
    assert!(
        value.contains("... and 5 more"),
        "Expected truncation message, got: {value}",
    );
}

#[test]
fn hover_on_used_export_exactly_10_references_no_truncation() {
    let root = test_root();
    let path = root.join("src/moderate.ts");
    let mut results = AnalysisResults::default();

    let locations: Vec<ReferenceLocation> = (1..=10)
        .map(|i| ReferenceLocation {
            path: root.join(format!("src/ref{i}.ts")),
            line: i,
            col: 0,
        })
        .collect();

    results.export_usages.push(ExportUsage {
        path: path.clone(),
        export_name: "moderate".to_string(),
        line: 1,
        col: 0,
        reference_count: 10,
        reference_locations: locations,
    });
    let duplication = DuplicationReport::default();
    let pos = Position {
        line: 0,
        character: 0,
    };

    let hover = build_hover_for_test(&results, &duplication, &path, pos).unwrap();
    let value = markup_value(&hover);
    for i in 1..=10 {
        assert!(value.contains(&format!("ref{i}.ts")));
    }
    assert!(!value.contains("... and"));
}

#[test]
fn hover_on_unresolved_import_at_boundary_columns() {
    let root = test_root();
    let path = root.join("src/app.ts");
    let mut results = AnalysisResults::default();
    results
        .unresolved_imports
        .push(UnresolvedImportFinding::with_actions(UnresolvedImport {
            path: path.clone(),
            specifier: "./mod".to_string(),
            line: 1,
            col: 0,
            specifier_col: 10,
        }));
    let duplication = DuplicationReport::default();

    let pos = Position {
        line: 0,
        character: 10,
    };
    assert!(build_hover_for_test(&results, &duplication, &path, pos).is_some());

    let pos = Position {
        line: 0,
        character: 16,
    };
    assert!(build_hover_for_test(&results, &duplication, &path, pos).is_some());

    let pos = Position {
        line: 0,
        character: 17,
    };
    assert!(build_hover_for_test(&results, &duplication, &path, pos).is_none());

    let pos = Position {
        line: 0,
        character: 9,
    };
    assert!(build_hover_for_test(&results, &duplication, &path, pos).is_none());
}

#[test]
fn hover_on_unused_export_at_exact_boundary_columns() {
    let root = test_root();
    let path = root.join("src/utils.ts");
    let mut results = AnalysisResults::default();
    results
        .unused_exports
        .push(UnusedExportFinding::with_actions(UnusedExport {
            path: path.clone(),
            export_name: "abc".to_string(),
            is_type_only: false,
            line: 1,
            col: 7,
            span_start: 0,
            is_re_export: false,
            deprecated: false,
            deprecated_reason: None,
        }));
    let duplication = DuplicationReport::default();

    let pos = Position {
        line: 0,
        character: 7,
    };
    assert!(build_hover_for_test(&results, &duplication, &path, pos).is_some());

    let pos = Position {
        line: 0,
        character: 9,
    };
    assert!(build_hover_for_test(&results, &duplication, &path, pos).is_some());

    let pos = Position {
        line: 0,
        character: 10,
    };
    assert!(build_hover_for_test(&results, &duplication, &path, pos).is_none());
}

#[test]
fn hover_on_unused_member_at_boundary_columns() {
    let root = test_root();
    let path = root.join("src/enums.ts");
    let mut results = AnalysisResults::default();
    results
        .unused_enum_members
        .push(UnusedEnumMemberFinding::with_actions(UnusedMember {
            path: path.clone(),
            parent_name: "Color".to_string(),
            member_name: "Red".to_string(),
            kind: MemberKind::EnumMember,
            line: 3,
            col: 4,
        }));
    let duplication = DuplicationReport::default();

    let pos = Position {
        line: 2,
        character: 4,
    };
    assert!(build_hover_for_test(&results, &duplication, &path, pos).is_some());

    let pos = Position {
        line: 2,
        character: 7,
    };
    assert!(build_hover_for_test(&results, &duplication, &path, pos).is_none());
}

#[test]
fn hover_duplication_with_more_than_10_other_instances() {
    let root = test_root();
    let path_main = root.join("src/main.ts");
    let results = AnalysisResults::default();

    let mut instances = vec![CloneInstance {
        is_symlink: false,
        file: path_main.clone(),
        start_line: 1,
        end_line: 5,
        start_col: 0,
        end_col: 10,
        fragment: "code".to_string(),
        added: None,
    }];
    for i in 1..=12 {
        instances.push(CloneInstance {
            is_symlink: false,
            file: root.join(format!("src/dup{i}.ts")),
            start_line: 10,
            end_line: 14,
            start_col: 0,
            end_col: 10,
            fragment: "code".to_string(),
            added: None,
        });
    }

    let duplication = DuplicationReport {
        clone_groups: vec![CloneGroup {
            instances,
            token_count: 30,
            line_count: 5,
            similarity: None,
            location: fallow_types::duplicates::CloneLocation::Source,
        }],
        clone_families: vec![],
        mirrored_directories: vec![],
        range_marker_problems: Vec::new(),
        stale_suppressions: Vec::new(),
        stats: DuplicationStats::default(),
    };

    let pos = Position {
        line: 2,
        character: 0,
    };
    let hover = build_hover_for_test(&results, &duplication, &path_main, pos).unwrap();
    let value = markup_value(&hover);
    assert!(value.contains("12 other instances"));
    for i in 1..=10 {
        assert!(
            value.contains(&format!("dup{i}.ts")),
            "Expected dup{i}.ts in hover"
        );
    }
    assert!(!value.contains("dup11.ts"));
    assert!(value.contains("... and 2 more"));
}

#[test]
fn hover_priority_unused_export_over_used_export() {
    let root = test_root();
    let path = root.join("src/utils.ts");
    let mut results = AnalysisResults::default();

    results
        .unused_exports
        .push(UnusedExportFinding::with_actions(UnusedExport {
            path: path.clone(),
            export_name: "foo".to_string(),
            is_type_only: false,
            line: 5,
            col: 0,
            span_start: 0,
            is_re_export: false,
            deprecated: false,
            deprecated_reason: None,
        }));
    results.export_usages.push(ExportUsage {
        path: path.clone(),
        export_name: "foo".to_string(),
        line: 5,
        col: 0,
        reference_count: 2,
        reference_locations: vec![],
    });
    let duplication = DuplicationReport::default();
    let pos = Position {
        line: 4,
        character: 1,
    };

    let hover = build_hover_for_test(&results, &duplication, &path, pos).unwrap();
    let value = markup_value(&hover);
    assert!(value.contains("not imported"));
}

#[test]
fn hover_on_unused_export_neutralizes_link_injection() {
    let root = test_root();
    let path = root.join("src/utils.ts");
    let crafted = "[click](command:vscode.open?evil)";
    let mut results = AnalysisResults::default();
    results
        .unused_exports
        .push(UnusedExportFinding::with_actions(UnusedExport {
            path: path.clone(),
            export_name: crafted.to_string(),
            is_type_only: false,
            line: 1,
            col: 0,
            span_start: 0,
            is_re_export: false,
            deprecated: false,
            deprecated_reason: None,
        }));
    let duplication = DuplicationReport::default();
    let pos = Position {
        line: 0,
        character: 1,
    };

    let hover = build_hover_for_test(&results, &duplication, &path, pos).unwrap();
    let value = markup_value(&hover);

    assert!(value.contains("`[click](command:vscode.open?evil)`"));
}

#[test]
fn hover_on_unused_export_with_backtick_in_name_uses_escalated_fence() {
    let root = test_root();
    let path = root.join("src/utils.ts");
    let crafted = "evil`](command:foo)";
    let mut results = AnalysisResults::default();
    results
        .unused_exports
        .push(UnusedExportFinding::with_actions(UnusedExport {
            path: path.clone(),
            export_name: crafted.to_string(),
            is_type_only: false,
            line: 1,
            col: 0,
            span_start: 0,
            is_re_export: false,
            deprecated: false,
            deprecated_reason: None,
        }));
    let duplication = DuplicationReport::default();
    let pos = Position {
        line: 0,
        character: 1,
    };

    let hover = build_hover_for_test(&results, &duplication, &path, pos).unwrap();
    let value = markup_value(&hover);

    assert!(value.contains("``evil`](command:foo)``"));
    assert!(!value.contains("``](command:"));
}

#[test]
fn hover_on_different_file_returns_none() {
    let root = test_root();
    let path_a = root.join("src/a.ts");
    let path_b = root.join("src/b.ts");

    let mut results = AnalysisResults::default();
    results
        .unused_exports
        .push(UnusedExportFinding::with_actions(UnusedExport {
            path: path_a,
            export_name: "foo".to_string(),
            is_type_only: false,
            line: 1,
            col: 0,
            span_start: 0,
            is_re_export: false,
            deprecated: false,
            deprecated_reason: None,
        }));
    let duplication = DuplicationReport::default();

    let pos = Position {
        line: 0,
        character: 0,
    };
    assert!(build_hover_for_test(&results, &duplication, &path_b, pos).is_none());
}

fn tainted_sink_finding(path: PathBuf) -> fallow_api::editor_results::SecurityFinding {
    fallow_api::editor_results::SecurityFinding {
        finding_id: String::new(),
        stable_finding_id: None,
        stable_id_input: None,
        candidate: fallow_api::editor_results::SecurityCandidate::default(),
        taint_flow: None,
        attack_surface: None,
        kind: fallow_api::editor_results::SecurityFindingKind::TaintedSink,
        category: Some("dangerous-html".to_string()),
        cwe: Some(79),
        path,
        line: 8,
        col: 6,
        evidence: "req.query.html flows into dangerouslySetInnerHTML".to_string(),
        source_backed: true,
        source_read: None,
        severity: SecuritySeverity::Low,
        trace: vec![],
        actions: vec![],
        dead_code: None,
        reachability: Some(fallow_api::editor_results::SecurityReachability {
            reachable_from_entry: true,
            reachable_from_untrusted_source: false,
            taint_confidence: None,
            untrusted_source_hop_count: None,
            untrusted_source_trace: vec![],
            blast_radius: 4,
            crosses_boundary: false,
        }),
        runtime: None,
    }
}

#[test]
fn hover_on_security_candidate() {
    let root = test_root();
    let path = root.join("src/render.ts");
    let mut results = AnalysisResults::default();
    results
        .security_findings
        .push(tainted_sink_finding(path.clone()));
    let duplication = DuplicationReport::default();
    let pos = Position {
        line: 7, // 1-based 8 -> 0-based 7
        character: 10,
    };

    let hover = build_hover_for_test(&results, &duplication, &path, pos).unwrap();
    let value = markup_value(&hover);
    assert!(value.contains("security candidate"));
    assert!(value.contains("unverified"));
    assert!(value.contains("CWE-79"));
    assert!(value.contains("source-backed yes"));
    assert!(value.contains("reachable from a runtime entry point yes"));
    assert!(value.contains("dangerouslySetInnerHTML"));
    assert!(value.contains("blast radius 4"));
    assert!(value.contains("Next:"));
    assert!(value.contains("fallow security --file render.ts"));
    let range = hover.range.unwrap();
    assert_eq!(range.start.line, 7);
    assert_eq!(range.start.character, 6);
}

#[test]
fn hover_off_security_candidate_line_returns_none() {
    let root = test_root();
    let path = root.join("src/render.ts");
    let mut results = AnalysisResults::default();
    results
        .security_findings
        .push(tainted_sink_finding(path.clone()));
    let duplication = DuplicationReport::default();

    // Wrong line.
    let pos = Position {
        line: 20,
        character: 6,
    };
    assert!(build_hover_for_test(&results, &duplication, &path, pos).is_none());

    // Before the anchor column.
    let pos = Position {
        line: 7,
        character: 2,
    };
    assert!(build_hover_for_test(&results, &duplication, &path, pos).is_none());
}

#[test]
fn hover_on_security_candidate_neutralizes_link_injection() {
    let root = test_root();
    let path = root.join("src/render.ts");
    let mut finding = tainted_sink_finding(path.clone());
    finding.evidence = "[click](command:vscode.open?evil)".to_string();
    let mut results = AnalysisResults::default();
    results.security_findings.push(finding);
    let duplication = DuplicationReport::default();
    let pos = Position {
        line: 7,
        character: 6,
    };

    let hover = build_hover_for_test(&results, &duplication, &path, pos).unwrap();
    let value = markup_value(&hover);
    assert!(value.contains("`[click](command:vscode.open?evil)`"));
}

// -------------------------------------------------------------------------
// Unrendered component (lines 466-503)
// -------------------------------------------------------------------------

#[test]
#[expect(
    clippy::cast_possible_truncation,
    reason = "test string lengths are trivially small"
)]
fn hover_on_unrendered_component() {
    let root = test_root();
    let path = root.join("src/components/MyCard.vue");
    let mut results = AnalysisResults::default();
    results.unrendered_components.push(
        fallow_api::editor_results::UnrenderedComponentFinding::with_actions(
            fallow_api::editor_results::UnrenderedComponent {
                path: path.clone(),
                component_name: "MyCard".to_string(),
                framework: "vue".to_string(),
                reachable_via: None,
                line: 1,
                col: 0,
            },
        ),
    );
    let duplication = DuplicationReport::default();
    let pos = Position {
        line: 0,
        character: 3,
    };

    let hover = build_hover_for_test(&results, &duplication, &path, pos).unwrap();
    let value = markup_value(&hover);
    assert!(value.contains("MyCard"));
    assert!(value.contains("rendered nowhere"));
    let range = hover.range.unwrap();
    assert_eq!(range.start.line, 0);
    assert_eq!(range.start.character, 0);
    assert_eq!(range.end.character, "MyCard".len() as u32);
}

#[test]
fn hover_on_unrendered_component_wrong_line_returns_none() {
    let root = test_root();
    let path = root.join("src/components/MyCard.vue");
    let mut results = AnalysisResults::default();
    results.unrendered_components.push(
        fallow_api::editor_results::UnrenderedComponentFinding::with_actions(
            fallow_api::editor_results::UnrenderedComponent {
                path: path.clone(),
                component_name: "MyCard".to_string(),
                framework: "vue".to_string(),
                reachable_via: None,
                line: 1,
                col: 0,
            },
        ),
    );
    let duplication = DuplicationReport::default();
    let pos = Position {
        line: 5,
        character: 0,
    };
    assert!(build_hover_for_test(&results, &duplication, &path, pos).is_none());
}

#[test]
fn hover_on_unrendered_component_wrong_col_returns_none() {
    let root = test_root();
    let path = root.join("src/components/MyCard.vue");
    let mut results = AnalysisResults::default();
    results.unrendered_components.push(
        fallow_api::editor_results::UnrenderedComponentFinding::with_actions(
            fallow_api::editor_results::UnrenderedComponent {
                path: path.clone(),
                component_name: "MyCard".to_string(),
                framework: "vue".to_string(),
                reachable_via: None,
                line: 1,
                col: 5,
            },
        ),
    );
    let duplication = DuplicationReport::default();
    let pos = Position {
        line: 0,
        character: 2,
    };
    assert!(build_hover_for_test(&results, &duplication, &path, pos).is_none());
}

// -------------------------------------------------------------------------
// Unused component prop (lines 516-553)
// -------------------------------------------------------------------------

#[test]
#[expect(
    clippy::cast_possible_truncation,
    reason = "test string lengths are trivially small"
)]
fn hover_on_unused_component_prop() {
    let root = test_root();
    let path = root.join("src/components/Button.vue");
    let mut results = AnalysisResults::default();
    results.unused_component_props.push(
        fallow_api::editor_results::UnusedComponentPropFinding::with_actions(
            fallow_api::editor_results::UnusedComponentProp {
                path: path.clone(),
                component_name: "Button".to_string(),
                prop_name: "variant".to_string(),
                line: 3,
                col: 2,
            },
        ),
    );
    let duplication = DuplicationReport::default();
    let pos = Position {
        line: 2,
        character: 5,
    };

    let hover = build_hover_for_test(&results, &duplication, &path, pos).unwrap();
    let value = markup_value(&hover);
    assert!(value.contains("variant"));
    assert!(value.contains("declared but referenced nowhere"));
    let range = hover.range.unwrap();
    assert_eq!(range.start.line, 2);
    assert_eq!(range.start.character, 2);
    assert_eq!(range.end.character, 2 + "variant".len() as u32);
}

#[test]
fn hover_on_unused_component_prop_wrong_col_returns_none() {
    let root = test_root();
    let path = root.join("src/components/Button.vue");
    let mut results = AnalysisResults::default();
    results.unused_component_props.push(
        fallow_api::editor_results::UnusedComponentPropFinding::with_actions(
            fallow_api::editor_results::UnusedComponentProp {
                path: path.clone(),
                component_name: "Button".to_string(),
                prop_name: "variant".to_string(),
                line: 3,
                col: 2,
            },
        ),
    );
    let duplication = DuplicationReport::default();
    let pos = Position {
        line: 2,
        character: 50,
    };
    assert!(build_hover_for_test(&results, &duplication, &path, pos).is_none());
}

// -------------------------------------------------------------------------
// Unused component emit (lines 566-603)
// -------------------------------------------------------------------------

#[test]
#[expect(
    clippy::cast_possible_truncation,
    reason = "test string lengths are trivially small"
)]
fn hover_on_unused_component_emit() {
    let root = test_root();
    let path = root.join("src/components/Form.vue");
    let mut results = AnalysisResults::default();
    results.unused_component_emits.push(
        fallow_api::editor_results::UnusedComponentEmitFinding::with_actions(
            fallow_api::editor_results::UnusedComponentEmit {
                path: path.clone(),
                component_name: "Form".to_string(),
                emit_name: "submit".to_string(),
                line: 5,
                col: 4,
            },
        ),
    );
    let duplication = DuplicationReport::default();
    let pos = Position {
        line: 4,
        character: 7,
    };

    let hover = build_hover_for_test(&results, &duplication, &path, pos).unwrap();
    let value = markup_value(&hover);
    assert!(value.contains("submit"));
    assert!(value.contains("declared but emitted nowhere"));
    let range = hover.range.unwrap();
    assert_eq!(range.start.line, 4);
    assert_eq!(range.start.character, 4);
    assert_eq!(range.end.character, 4 + "submit".len() as u32);
}

#[test]
fn hover_on_unused_component_emit_wrong_col_returns_none() {
    let root = test_root();
    let path = root.join("src/components/Form.vue");
    let mut results = AnalysisResults::default();
    results.unused_component_emits.push(
        fallow_api::editor_results::UnusedComponentEmitFinding::with_actions(
            fallow_api::editor_results::UnusedComponentEmit {
                path: path.clone(),
                component_name: "Form".to_string(),
                emit_name: "submit".to_string(),
                line: 5,
                col: 4,
            },
        ),
    );
    let duplication = DuplicationReport::default();
    let pos = Position {
        line: 4,
        character: 100,
    };
    assert!(build_hover_for_test(&results, &duplication, &path, pos).is_none());
}

// -------------------------------------------------------------------------
// Unused Angular component input (lines 616-653)
// -------------------------------------------------------------------------

#[test]
#[expect(
    clippy::cast_possible_truncation,
    reason = "test string lengths are trivially small"
)]
fn hover_on_unused_component_input() {
    let root = test_root();
    let path = root.join("src/app/card/card.component.ts");
    let mut results = AnalysisResults::default();
    results.unused_component_inputs.push(
        fallow_api::editor_results::UnusedComponentInputFinding::with_actions(
            fallow_api::editor_results::UnusedComponentInput {
                path: path.clone(),
                component_name: "CardComponent".to_string(),
                input_name: "title".to_string(),
                line: 7,
                col: 2,
            },
        ),
    );
    let duplication = DuplicationReport::default();
    let pos = Position {
        line: 6,
        character: 4,
    };

    let hover = build_hover_for_test(&results, &duplication, &path, pos).unwrap();
    let value = markup_value(&hover);
    assert!(value.contains("title"));
    assert!(value.contains("declared but read nowhere"));
    let range = hover.range.unwrap();
    assert_eq!(range.start.line, 6);
    assert_eq!(range.start.character, 2);
    assert_eq!(range.end.character, 2 + "title".len() as u32);
}

#[test]
fn hover_on_unused_component_input_wrong_line_returns_none() {
    let root = test_root();
    let path = root.join("src/app/card/card.component.ts");
    let mut results = AnalysisResults::default();
    results.unused_component_inputs.push(
        fallow_api::editor_results::UnusedComponentInputFinding::with_actions(
            fallow_api::editor_results::UnusedComponentInput {
                path: path.clone(),
                component_name: "CardComponent".to_string(),
                input_name: "title".to_string(),
                line: 7,
                col: 2,
            },
        ),
    );
    let duplication = DuplicationReport::default();
    let pos = Position {
        line: 20,
        character: 2,
    };
    assert!(build_hover_for_test(&results, &duplication, &path, pos).is_none());
}

// -------------------------------------------------------------------------
// Unused Angular component output (lines 666-703)
// -------------------------------------------------------------------------

#[test]
#[expect(
    clippy::cast_possible_truncation,
    reason = "test string lengths are trivially small"
)]
fn hover_on_unused_component_output() {
    let root = test_root();
    let path = root.join("src/app/counter/counter.component.ts");
    let mut results = AnalysisResults::default();
    results.unused_component_outputs.push(
        fallow_api::editor_results::UnusedComponentOutputFinding::with_actions(
            fallow_api::editor_results::UnusedComponentOutput {
                path: path.clone(),
                component_name: "CounterComponent".to_string(),
                output_name: "changed".to_string(),
                line: 10,
                col: 4,
            },
        ),
    );
    let duplication = DuplicationReport::default();
    let pos = Position {
        line: 9,
        character: 6,
    };

    let hover = build_hover_for_test(&results, &duplication, &path, pos).unwrap();
    let value = markup_value(&hover);
    assert!(value.contains("changed"));
    assert!(value.contains("declared but emitted nowhere"));
    let range = hover.range.unwrap();
    assert_eq!(range.start.line, 9);
    assert_eq!(range.start.character, 4);
    assert_eq!(range.end.character, 4 + "changed".len() as u32);
}

#[test]
fn hover_on_unused_component_output_wrong_col_returns_none() {
    let root = test_root();
    let path = root.join("src/app/counter/counter.component.ts");
    let mut results = AnalysisResults::default();
    results.unused_component_outputs.push(
        fallow_api::editor_results::UnusedComponentOutputFinding::with_actions(
            fallow_api::editor_results::UnusedComponentOutput {
                path: path.clone(),
                component_name: "CounterComponent".to_string(),
                output_name: "changed".to_string(),
                line: 10,
                col: 4,
            },
        ),
    );
    let duplication = DuplicationReport::default();
    let pos = Position {
        line: 9,
        character: 200,
    };
    assert!(build_hover_for_test(&results, &duplication, &path, pos).is_none());
}

// -------------------------------------------------------------------------
// Unused Svelte dispatched event (lines 716-753)
// -------------------------------------------------------------------------

#[test]
#[expect(
    clippy::cast_possible_truncation,
    reason = "test string lengths are trivially small"
)]
fn hover_on_unused_svelte_event() {
    let root = test_root();
    let path = root.join("src/lib/Notification.svelte");
    let mut results = AnalysisResults::default();
    results.unused_svelte_events.push(
        fallow_api::editor_results::UnusedSvelteEventFinding::with_actions(
            fallow_api::editor_results::UnusedSvelteEvent {
                path: path.clone(),
                component_name: "Notification".to_string(),
                event_name: "close".to_string(),
                line: 4,
                col: 0,
            },
        ),
    );
    let duplication = DuplicationReport::default();
    let pos = Position {
        line: 3,
        character: 3,
    };

    let hover = build_hover_for_test(&results, &duplication, &path, pos).unwrap();
    let value = markup_value(&hover);
    assert!(value.contains("close"));
    assert!(value.contains("dispatched but listened to nowhere"));
    let range = hover.range.unwrap();
    assert_eq!(range.start.line, 3);
    assert_eq!(range.start.character, 0);
    assert_eq!(range.end.character, "close".len() as u32);
}

#[test]
fn hover_on_unused_svelte_event_wrong_line_returns_none() {
    let root = test_root();
    let path = root.join("src/lib/Notification.svelte");
    let mut results = AnalysisResults::default();
    results.unused_svelte_events.push(
        fallow_api::editor_results::UnusedSvelteEventFinding::with_actions(
            fallow_api::editor_results::UnusedSvelteEvent {
                path: path.clone(),
                component_name: "Notification".to_string(),
                event_name: "close".to_string(),
                line: 4,
                col: 0,
            },
        ),
    );
    let duplication = DuplicationReport::default();
    let pos = Position {
        line: 10,
        character: 0,
    };
    assert!(build_hover_for_test(&results, &duplication, &path, pos).is_none());
}

// -------------------------------------------------------------------------
// Unused Next.js server action (lines 766-803)
// -------------------------------------------------------------------------

#[test]
#[expect(
    clippy::cast_possible_truncation,
    reason = "test string lengths are trivially small"
)]
fn hover_on_unused_server_action() {
    let root = test_root();
    let path = root.join("src/app/actions.ts");
    let mut results = AnalysisResults::default();
    results.unused_server_actions.push(
        fallow_api::editor_results::UnusedServerActionFinding::with_actions(
            fallow_api::editor_results::UnusedServerAction {
                path: path.clone(),
                action_name: "deleteUser".to_string(),
                line: 8,
                col: 16,
            },
        ),
    );
    let duplication = DuplicationReport::default();
    let pos = Position {
        line: 7,
        character: 20,
    };

    let hover = build_hover_for_test(&results, &duplication, &path, pos).unwrap();
    let value = markup_value(&hover);
    assert!(value.contains("deleteUser"));
    assert!(value.contains("use server"));
    assert!(value.contains("no code in this project references it"));
    let range = hover.range.unwrap();
    assert_eq!(range.start.line, 7);
    assert_eq!(range.start.character, 16);
    assert_eq!(range.end.character, 16 + "deleteUser".len() as u32);
}

#[test]
fn hover_on_unused_server_action_wrong_col_returns_none() {
    let root = test_root();
    let path = root.join("src/app/actions.ts");
    let mut results = AnalysisResults::default();
    results.unused_server_actions.push(
        fallow_api::editor_results::UnusedServerActionFinding::with_actions(
            fallow_api::editor_results::UnusedServerAction {
                path: path.clone(),
                action_name: "deleteUser".to_string(),
                line: 8,
                col: 16,
            },
        ),
    );
    let duplication = DuplicationReport::default();
    let pos = Position {
        line: 7,
        character: 0,
    };
    assert!(build_hover_for_test(&results, &duplication, &path, pos).is_none());
}

// -------------------------------------------------------------------------
// Unused SvelteKit Route data return key (lines 816-853)
// -------------------------------------------------------------------------

#[test]
#[expect(
    clippy::cast_possible_truncation,
    reason = "test string lengths are trivially small"
)]
fn hover_on_unused_load_data_key() {
    let root = test_root();
    let path = root.join("src/routes/blog/+page.server.ts");
    let mut results = AnalysisResults::default();
    results.unused_load_data_keys.push(
        fallow_api::editor_results::UnusedLoadDataKeyFinding::with_actions(
            fallow_api::editor_results::UnusedLoadDataKey {
                path: path.clone(),
                key_name: "posts".to_string(),
                line: 12,
                col: 4,
                route_dir: Some("src/routes/blog".to_string()),
            },
        ),
    );
    let duplication = DuplicationReport::default();
    let pos = Position {
        line: 11,
        character: 6,
    };

    let hover = build_hover_for_test(&results, &duplication, &path, pos).unwrap();
    let value = markup_value(&hover);
    assert!(value.contains("posts"));
    assert!(value.contains("Route data return key"));
    assert!(value.contains("read by no consumer"));
    let range = hover.range.unwrap();
    assert_eq!(range.start.line, 11);
    assert_eq!(range.start.character, 4);
    assert_eq!(range.end.character, 4 + "posts".len() as u32);
}

#[test]
fn hover_on_unused_load_data_key_wrong_line_returns_none() {
    let root = test_root();
    let path = root.join("src/routes/blog/+page.server.ts");
    let mut results = AnalysisResults::default();
    results.unused_load_data_keys.push(
        fallow_api::editor_results::UnusedLoadDataKeyFinding::with_actions(
            fallow_api::editor_results::UnusedLoadDataKey {
                path: path.clone(),
                key_name: "posts".to_string(),
                line: 12,
                col: 4,
                route_dir: None,
            },
        ),
    );
    let duplication = DuplicationReport::default();
    let pos = Position {
        line: 0,
        character: 4,
    };
    assert!(build_hover_for_test(&results, &duplication, &path, pos).is_none());
}

#[test]
fn hover_on_unused_load_data_key_wrong_col_returns_none() {
    let root = test_root();
    let path = root.join("src/routes/blog/+page.server.ts");
    let mut results = AnalysisResults::default();
    results.unused_load_data_keys.push(
        fallow_api::editor_results::UnusedLoadDataKeyFinding::with_actions(
            fallow_api::editor_results::UnusedLoadDataKey {
                path: path.clone(),
                key_name: "posts".to_string(),
                line: 12,
                col: 4,
                route_dir: None,
            },
        ),
    );
    let duplication = DuplicationReport::default();
    let pos = Position {
        line: 11,
        character: 0,
    };
    assert!(build_hover_for_test(&results, &duplication, &path, pos).is_none());
}

// -------------------------------------------------------------------------
// Security: ClientServerLeak next step (line 198-200), dead-code branch (202-205)
// -------------------------------------------------------------------------

#[test]
fn hover_on_client_server_leak_security_candidate() {
    let root = test_root();
    let path = root.join("src/client/Secrets.tsx");
    let finding = fallow_api::editor_results::SecurityFinding {
        finding_id: String::new(),
        stable_finding_id: None,
        stable_id_input: None,
        candidate: fallow_api::editor_results::SecurityCandidate::default(),
        taint_flow: None,
        attack_surface: None,
        kind: fallow_api::editor_results::SecurityFindingKind::ClientServerLeak,
        category: None,
        cwe: None,
        path: path.clone(),
        line: 3,
        col: 0,
        evidence: "process.env.SECRET_KEY imported into client bundle".to_string(),
        source_backed: false,
        source_read: None,
        severity: fallow_api::editor_results::SecuritySeverity::High,
        trace: vec![],
        actions: vec![],
        dead_code: None,
        reachability: None,
        runtime: None,
    };
    let mut results = AnalysisResults::default();
    results.security_findings.push(finding);
    let duplication = DuplicationReport::default();
    let pos = Position {
        line: 2,
        character: 5,
    };

    let hover = build_hover_for_test(&results, &duplication, &path, pos).unwrap();
    let value = markup_value(&hover);
    assert!(value.contains("client-server-leak"));
    assert!(value.contains("source-backed no"));
    assert!(value.contains("reachable from a runtime entry point unknown"));
    assert!(value.contains("type-only"));
    assert!(value.contains("process.env.SECRET_KEY"));
}

#[test]
fn hover_on_tainted_sink_with_dead_code_context() {
    let root = test_root();
    let path = root.join("src/utils/xss.ts");
    let mut finding = tainted_sink_finding(path.clone());
    finding.dead_code = Some(fallow_api::editor_results::SecurityDeadCodeContext {
        kind: fallow_api::editor_results::SecurityDeadCodeKind::UnusedExport,
        export_name: Some("renderHtml".to_string()),
        line: Some(8),
        guidance: "Verify the dead-code finding and delete the code if safe before hardening."
            .to_string(),
    });
    let mut results = AnalysisResults::default();
    results.security_findings.push(finding);
    let duplication = DuplicationReport::default();
    let pos = Position {
        line: 7,
        character: 10,
    };

    let hover = build_hover_for_test(&results, &duplication, &path, pos).unwrap();
    let value = markup_value(&hover);
    assert!(value.contains("dead-code:"));
    assert!(value.contains("Verify the dead-code finding"));
    assert!(value.contains("Next: verify the dead-code finding"));
}

#[test]
fn hover_on_tainted_sink_with_boundary_crossing() {
    let root = test_root();
    let path = root.join("src/api/query.ts");
    let mut finding = tainted_sink_finding(path.clone());
    if let Some(ref mut reach) = finding.reachability {
        reach.crosses_boundary = true;
        reach.blast_radius = 7;
    }
    let mut results = AnalysisResults::default();
    results.security_findings.push(finding);
    let duplication = DuplicationReport::default();
    let pos = Position {
        line: 7,
        character: 10,
    };

    let hover = build_hover_for_test(&results, &duplication, &path, pos).unwrap();
    let value = markup_value(&hover);
    assert!(value.contains("blast radius 7"));
    assert!(value.contains("crosses an architecture boundary"));
}

// -------------------------------------------------------------------------
// Security: col-before-anchor guard (line 107-108)
// -------------------------------------------------------------------------

#[test]
fn hover_on_security_candidate_col_before_anchor_returns_none() {
    let root = test_root();
    let path = root.join("src/render.ts");
    let mut results = AnalysisResults::default();
    results
        .security_findings
        .push(tainted_sink_finding(path.clone()));
    let duplication = DuplicationReport::default();

    let pos = Position {
        line: 7,
        character: 5,
    };
    assert!(build_hover_for_test(&results, &duplication, &path, pos).is_none());
}

// -------------------------------------------------------------------------
// build_hover dispatch lines 43-73 (new check_* returns exercised via
// priority ordering: unrendered wins over prop, etc.)
// -------------------------------------------------------------------------

#[test]
fn unused_file_takes_priority_over_unrendered_component() {
    let root = test_root();
    let path = root.join("src/components/Dead.vue");
    let mut results = AnalysisResults::default();
    results
        .unused_files
        .push(UnusedFileFinding::with_actions(UnusedFile {
            path: path.clone(),
        }));
    results.unrendered_components.push(
        fallow_api::editor_results::UnrenderedComponentFinding::with_actions(
            fallow_api::editor_results::UnrenderedComponent {
                path: path.clone(),
                component_name: "Dead".to_string(),
                framework: "vue".to_string(),
                reachable_via: None,
                line: 1,
                col: 0,
            },
        ),
    );
    let duplication = DuplicationReport::default();
    let pos = Position {
        line: 0,
        character: 0,
    };

    let hover = build_hover_for_test(&results, &duplication, &path, pos).unwrap();
    let value = markup_value(&hover);
    assert!(
        value.contains("not imported"),
        "Expected unused-file hover, got: {value}"
    );
}

// -------------------------------------------------------------------------
// Duplication: branch where others is non-empty (line 919-920 + 979-983)
// -------------------------------------------------------------------------

#[test]
fn hover_duplication_single_other_shows_singular_word() {
    let root = test_root();
    let path_a = root.join("src/alpha.ts");
    let path_b = root.join("src/beta.ts");
    let results = AnalysisResults::default();
    let duplication = DuplicationReport {
        clone_groups: vec![CloneGroup {
            instances: vec![
                CloneInstance {
                    is_symlink: false,
                    file: path_a.clone(),
                    start_line: 1,
                    end_line: 5,
                    start_col: 0,
                    end_col: 10,
                    fragment: "dup".to_string(),
                    added: None,
                },
                CloneInstance {
                    is_symlink: false,
                    file: path_b,
                    start_line: 10,
                    end_line: 14,
                    start_col: 0,
                    end_col: 10,
                    fragment: "dup".to_string(),
                    added: None,
                },
            ],
            token_count: 20,
            line_count: 5,
            similarity: None,
            location: fallow_types::duplicates::CloneLocation::Source,
        }],
        clone_families: vec![],
        mirrored_directories: vec![],
        range_marker_problems: Vec::new(),
        stale_suppressions: Vec::new(),
        stats: DuplicationStats {
            total_files: 2,
            files_with_clones: 2,
            total_lines: 50,
            duplicated_lines: 10,
            total_tokens: 200,
            duplicated_tokens: 40,
            clone_groups: 1,
            clone_families: 0,
            clone_instances: 2,
            duplication_percentage: 20.0,
            clone_groups_below_min_occurrences: 0,
            clone_groups_below_test_minimum: 0,
            clone_groups_ignored: 0,
            near_candidates_skipped: 0,
        },
    };

    let pos = Position {
        line: 2,
        character: 0,
    };
    let hover = build_hover_for_test(&results, &duplication, &path_a, pos).unwrap();
    let value = markup_value(&hover);
    assert!(
        value.contains("1 other instance"),
        "Expected singular form, got: {value}"
    );
    assert!(value.contains("beta.ts"));
}

// -------------------------------------------------------------------------
// Duplication: more-than-10-others overflow (lines 976-983)
// -------------------------------------------------------------------------

#[test]
fn hover_duplication_more_than_10_others_shows_overflow_line() {
    let root = test_root();
    let path_main = root.join("src/main.ts");
    let results = AnalysisResults::default();

    let mut instances = vec![CloneInstance {
        is_symlink: false,
        file: path_main.clone(),
        start_line: 1,
        end_line: 5,
        start_col: 0,
        end_col: 10,
        fragment: "code".to_string(),
        added: None,
    }];
    for i in 1..=12_usize {
        instances.push(CloneInstance {
            is_symlink: false,
            file: root.join(format!("src/other{i}.ts")),
            start_line: 10,
            end_line: 14,
            start_col: 0,
            end_col: 10,
            fragment: "code".to_string(),
            added: None,
        });
    }
    let duplication = DuplicationReport {
        clone_groups: vec![CloneGroup {
            instances,
            token_count: 30,
            line_count: 5,
            similarity: None,
            location: fallow_types::duplicates::CloneLocation::Source,
        }],
        clone_families: vec![],
        mirrored_directories: vec![],
        range_marker_problems: Vec::new(),
        stale_suppressions: Vec::new(),
        stats: DuplicationStats {
            total_files: 13,
            files_with_clones: 13,
            total_lines: 200,
            duplicated_lines: 65,
            total_tokens: 500,
            duplicated_tokens: 390,
            clone_groups: 1,
            clone_families: 0,
            clone_instances: 13,
            duplication_percentage: 32.0,
            clone_groups_below_min_occurrences: 0,
            clone_groups_below_test_minimum: 0,
            clone_groups_ignored: 0,
            near_candidates_skipped: 0,
        },
    };

    let pos = Position {
        line: 2,
        character: 0,
    };
    let hover = build_hover_for_test(&results, &duplication, &path_main, pos).unwrap();
    let value = markup_value(&hover);
    assert!(
        value.contains("... and 2 more"),
        "Expected overflow line, got: {value}",
    );
}

// -------------------------------------------------------------------------
// Store member hover (lines 417-422 - the store_iter arm)
// -------------------------------------------------------------------------

#[test]
fn hover_on_unused_store_member_wrong_col_returns_none() {
    let root = test_root();
    let path = root.join("src/store.ts");
    let mut results = AnalysisResults::default();
    results
        .unused_store_members
        .push(UnusedStoreMemberFinding::with_actions(UnusedMember {
            path: path.clone(),
            parent_name: "useUserStore".to_string(),
            member_name: "logout".to_string(),
            kind: MemberKind::StoreMember,
            line: 15,
            col: 4,
        }));
    let duplication = DuplicationReport::default();

    let pos = Position {
        line: 14,
        character: 100,
    };
    assert!(build_hover_for_test(&results, &duplication, &path, pos).is_none());
}

// -------------------------------------------------------------------------
// Unresolved import: path-mismatch guard (line 868-873 area)
// -------------------------------------------------------------------------

#[test]
fn hover_on_unresolved_import_wrong_file_returns_none() {
    let root = test_root();
    let path_a = root.join("src/a.ts");
    let path_b = root.join("src/b.ts");
    let mut results = AnalysisResults::default();
    results
        .unresolved_imports
        .push(UnresolvedImportFinding::with_actions(UnresolvedImport {
            path: path_a,
            specifier: "./missing".to_string(),
            line: 1,
            col: 0,
            specifier_col: 10,
        }));
    let duplication = DuplicationReport::default();
    let pos = Position {
        line: 0,
        character: 12,
    };
    assert!(build_hover_for_test(&results, &duplication, &path_b, pos).is_none());
}

fn card_intel(path: PathBuf) -> ReactComponentIntel {
    ReactComponentIntel {
        path,
        component_name: "Card".to_string(),
        anchor_line: 7,
        anchor_col: 13,
        render_sites: 12,
        distinct_parents: 8,
        prop_count: 2,
        hooks: ReactHookSummary {
            state: 1,
            effect: 1,
            ..ReactHookSummary::default()
        },
        props: vec![
            ReactPropIntel {
                name: "title".to_string(),
                anchor_line: 8,
                anchor_col: 2,
                used_in_body: true,
                passed_from_sites: 3,
                drill: None,
            },
            ReactPropIntel {
                name: "subtitle".to_string(),
                anchor_line: 9,
                anchor_col: 2,
                used_in_body: false,
                passed_from_sites: 0,
                drill: None,
            },
        ],
    }
}

#[test]
fn hover_on_react_prop_read_and_passed() {
    let root = test_root();
    let path = root.join("src/Card.tsx");
    let mut results = AnalysisResults::default();
    results.react_component_intel.push(card_intel(path.clone()));
    let duplication = DuplicationReport::default();
    // On the `title` prop anchor (1-based line 8 -> 0-based 7, col 2-7).
    let pos = Position {
        line: 7,
        character: 3,
    };

    let hover = build_hover_for_test(&results, &duplication, &path, pos).unwrap();
    let value = markup_value(&hover);
    assert!(value.contains("title"), "names the prop: {value}");
    assert!(value.contains("read in body"), "read state: {value}");
    assert!(
        value.contains("passed from 3 call sites"),
        "pass count: {value}"
    );
}

#[test]
fn hover_on_react_prop_unread_and_zero_passes() {
    let root = test_root();
    let path = root.join("src/Card.tsx");
    let mut results = AnalysisResults::default();
    results.react_component_intel.push(card_intel(path.clone()));
    let duplication = DuplicationReport::default();
    // On the `subtitle` prop anchor (1-based line 9 -> 0-based 8).
    let pos = Position {
        line: 8,
        character: 4,
    };

    let hover = build_hover_for_test(&results, &duplication, &path, pos).unwrap();
    let value = markup_value(&hover);
    assert!(value.contains("subtitle"), "names the prop: {value}");
    assert!(value.contains("not read in body"), "read state: {value}");
    // Singular "0 call sites".
    assert!(
        value.contains("passed from 0 call sites"),
        "pass count: {value}"
    );
}

#[test]
fn hover_on_react_prop_single_call_site_is_singular() {
    let root = test_root();
    let path = root.join("src/Card.tsx");
    let mut results = AnalysisResults::default();
    let mut intel = card_intel(path.clone());
    intel.props[0].passed_from_sites = 1;
    results.react_component_intel.push(intel);
    let duplication = DuplicationReport::default();
    let pos = Position {
        line: 7,
        character: 3,
    };

    let hover = build_hover_for_test(&results, &duplication, &path, pos).unwrap();
    let value = markup_value(&hover);
    assert!(
        value.contains("passed from 1 call site"),
        "singular call site: {value}"
    );
    assert!(!value.contains("1 call sites"), "no plural-s: {value}");
}

#[test]
fn hover_on_react_prop_with_drill_renders_trace() {
    let root = test_root();
    let path = root.join("src/Card.tsx");
    let mut results = AnalysisResults::default();
    let mut intel = card_intel(path.clone());
    // Attach a drill trace to the `title` prop: forwarded 3 levels through
    // Page > Layout > Sidebar > Profile.
    intel.props[0].drill = Some(ReactPropDrill {
        depth: 3,
        hops: vec![
            "Page".to_string(),
            "Layout".to_string(),
            "Sidebar".to_string(),
            "Profile".to_string(),
        ],
    });
    results.react_component_intel.push(intel);
    let duplication = DuplicationReport::default();
    let pos = Position {
        line: 7,
        character: 3,
    };

    let hover = build_hover_for_test(&results, &duplication, &path, pos).unwrap();
    let value = markup_value(&hover);
    // The base read/passed line is preserved.
    assert!(value.contains("read in body"), "base read state: {value}");
    assert!(
        value.contains("passed from 3 call sites"),
        "base pass count: {value}"
    );
    // The drill trace renders the depth and the ordered chain.
    assert!(
        value.contains("forwarded 3 levels"),
        "drill depth line: {value}"
    );
    assert!(value.contains("Page"), "chain head: {value}");
    assert!(value.contains("Profile"), "chain tail: {value}");
    assert!(value.contains(" > "), "chain separator: {value}");
}

#[test]
fn hover_on_react_prop_single_level_drill_is_singular() {
    let root = test_root();
    let path = root.join("src/Card.tsx");
    let mut results = AnalysisResults::default();
    let mut intel = card_intel(path.clone());
    intel.props[0].drill = Some(ReactPropDrill {
        depth: 1,
        hops: vec!["Page".to_string()],
    });
    results.react_component_intel.push(intel);
    let duplication = DuplicationReport::default();
    let pos = Position {
        line: 7,
        character: 3,
    };

    let hover = build_hover_for_test(&results, &duplication, &path, pos).unwrap();
    let value = markup_value(&hover);
    assert!(
        value.contains("forwarded 1 level:"),
        "singular level: {value}"
    );
    assert!(!value.contains("1 levels"), "no plural-s: {value}");
}

#[test]
fn hover_on_react_component_anchor_shows_summary() {
    let root = test_root();
    let path = root.join("src/Card.tsx");
    let mut results = AnalysisResults::default();
    results.react_component_intel.push(card_intel(path.clone()));
    let duplication = DuplicationReport::default();
    // On the component name anchor (1-based line 7 -> 0-based 6, col 13).
    let pos = Position {
        line: 6,
        character: 15,
    };

    let hover = build_hover_for_test(&results, &duplication, &path, pos).unwrap();
    let value = markup_value(&hover);
    assert!(value.contains("Card"), "names the component: {value}");
    assert!(
        value.contains("rendered 12x (8 parents)"),
        "render: {value}"
    );
    assert!(value.contains("2 props"), "prop count: {value}");
    assert!(
        value.contains("2 hooks (1 state, 1 effect)"),
        "hooks: {value}"
    );
}

#[test]
fn hover_react_prop_finding_wins_over_intel() {
    // A real unused-component-prop finding and the descriptive intel anchor
    // the same prop position; the finding hover must win (it is checked
    // first in build_hover).
    let root = test_root();
    let path = root.join("src/Card.tsx");
    let mut results = AnalysisResults::default();
    results.unused_component_props.push(
        fallow_api::editor_results::UnusedComponentPropFinding::with_actions(
            fallow_api::editor_results::UnusedComponentProp {
                path: path.clone(),
                component_name: "Card".to_string(),
                prop_name: "subtitle".to_string(),
                line: 9,
                col: 2,
            },
        ),
    );
    results.react_component_intel.push(card_intel(path.clone()));
    let duplication = DuplicationReport::default();
    // On the `subtitle` anchor (1-based line 9 -> 0-based 8, col 2).
    let pos = Position {
        line: 8,
        character: 3,
    };

    let hover = build_hover_for_test(&results, &duplication, &path, pos).unwrap();
    let value = markup_value(&hover);
    // The finding's wording, not the intel's "not read in body / passed".
    assert!(
        value.contains("referenced nowhere in this component"),
        "finding hover wins: {value}"
    );
    assert!(
        !value.contains("passed from"),
        "intel hover did not fire: {value}"
    );
}
