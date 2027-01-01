//! The edit of each rule that offers a `fallow-ignore-next-line` action.

use std::path::{Path, PathBuf};

use ls_types::{CodeAction, CodeActionKind, CodeActionOrCommand, Position, Range, TextEdit, Uri};

use crate::code_actions::{CodeActionInput, DocumentText, build_code_action_response};
use crate::editor::EditorAnalysisResults as AnalysisResults;
use crate::editor::editor_results::{
    ConstantParameter, ConstantParameterFinding, ConstantParameterReason, LowSignalTest,
    LowSignalTestCategory, LowSignalTestFinding, NamespaceEscape, NamespaceEscapeFinding,
    NamespaceEscapeReason, SecurityCandidate, SecurityFinding, SecurityFindingKind,
    SecuritySeverity, TestOnlyExport, TestOnlyExportFinding,
};
use fallow_types::output_dead_code::{
    AbsentComponentPropFinding, MissingUniqueConstraintFinding, TestImporters,
};
use fallow_types::results::{AbsentComponentProp, MissingUniqueConstraint};

/// The one-based line of each finding in the sources of the table.
const FINDING_LINE: u32 = 2;

struct Case {
    token: &'static str,
    /// The finding is on the second line.
    source: &'static str,
    /// The same document, where the second line no longer has the anchor of
    /// the finding. `None` for a rule without a check of the anchor text.
    moved_anchor: Option<&'static str>,
    indent: &'static str,
    title: &'static str,
    /// Whether the rule also compares the buffer with the file on disk.
    reads_saved_file: bool,
    add: fn(&mut AnalysisResults, PathBuf),
}

const CASES: [Case; 11] = [
    Case {
        token: "absent-component-prop",
        source: "type Props = {\n\thighlight?: boolean\n};\n",
        moved_anchor: Some("type Props = {\n\thighlighted?: boolean\n};\n"),
        indent: "\t",
        title: "Dismiss optional prop review on this line (Card.highlight)",
        reads_saved_file: true,
        add: add_absent_prop,
    },
    Case {
        token: "constant-parameter",
        source: "// header\n  compact: boolean,\n",
        moved_anchor: Some("// header\n   compact: boolean,\n"),
        indent: "  ",
        title: "Keep parameter 'compact' of 'format' (suppress on this line)",
        reads_saved_file: true,
        add: add_constant_parameter,
    },
    Case {
        token: "unused-return-key",
        source: "return {\n  0x10: 1,\n};\n",
        moved_anchor: Some("return {\n  0x20: 1,\n};\n"),
        indent: "  ",
        title: "Keep the returned key '16' of 'make' (suppress on this line)",
        reads_saved_file: true,
        add: add_unused_return_key,
    },
    Case {
        token: "unused-argument-key",
        source: "interface Input {\n  'source': string;\n}\n",
        moved_anchor: Some("interface Input {\n  'origin': string;\n}\n"),
        indent: "  ",
        title: "Keep the argument key 'source' of 'describe' (suppress on this line)",
        reads_saved_file: true,
        add: add_unused_argument_key,
    },
    Case {
        token: "absent-component-slot",
        source: "<template>\n  <slot name=\"footer\" />\n</template>\n",
        moved_anchor: Some("<template>\n  <p>footer</p>\n</template>\n"),
        indent: "  ",
        title: "Keep the slot 'footer' of 'Notice' (suppress on this line)",
        reads_saved_file: true,
        add: add_absent_component_slot,
    },
    Case {
        token: "absent-component-listener",
        source: "const emit = defineEmits<{\n  reset: [];\n}>();\n",
        moved_anchor: Some("const emit = defineEmits<{\n  close: [];\n}>();\n"),
        indent: "  ",
        title: "Keep the event 'reset' of 'Notice' (suppress on this line)",
        reads_saved_file: true,
        add: add_absent_component_listener,
    },
    Case {
        token: "namespace-escape",
        source: "// header\nimport * as Formats from './formats';\n",
        moved_anchor: Some("// header\nimport * as Other from './other';\n"),
        indent: "",
        title: "Keep namespace 'Formats' as a whole object (suppress on this line)",
        reads_saved_file: true,
        add: add_namespace_escape,
    },
    Case {
        token: "test-only-export",
        source: "// header\n    export const seam = 1;\n",
        moved_anchor: Some("// header\n    export const other = 1;\n"),
        indent: "    ",
        title: "Keep 'seam' as an export for tests (suppress on this line)",
        reads_saved_file: true,
        add: add_test_only_export,
    },
    Case {
        token: "low-signal-test",
        source: "describe('suite', () => {\n \tit('case', () => {});\n});\n",
        moved_anchor: None,
        indent: " \t",
        title: "Suppress low-signal-test (smoke) on this line",
        reads_saved_file: true,
        add: add_low_signal_test,
    },
    Case {
        token: "missing-unique-constraint",
        source: "// header\n    await db.user.create({ data: { email } });\n",
        moved_anchor: None,
        indent: "    ",
        title: "Suppress missing-unique-constraint on this line",
        reads_saved_file: true,
        add: add_missing_unique_constraint,
    },
    Case {
        token: "dangerous-html",
        source: "// header\n  render(input);\n",
        moved_anchor: None,
        indent: "  ",
        title: "Dismiss this security candidate on this line (Dangerous HTML sink (CWE-79))",
        reads_saved_file: false,
        add: add_security_sink,
    },
];

fn add_absent_prop(results: &mut AnalysisResults, path: PathBuf) {
    results
        .absent_component_props
        .push(AbsentComponentPropFinding::with_actions(
            AbsentComponentProp {
                path,
                component_name: "Card".to_string(),
                prop_name: "highlight".to_string(),
                framework: "react".to_string(),
                line: FINDING_LINE,
                col: 1,
                has_default: true,
                inspected_call_sites: vec![],
                explanation: String::new(),
            },
        ));
}

fn add_constant_parameter(results: &mut AnalysisResults, path: PathBuf) {
    results
        .constant_parameters
        .push(ConstantParameterFinding::with_actions(ConstantParameter {
            path,
            function_name: "format".to_string(),
            parameter_name: "compact".to_string(),
            option_key: None,
            parameter_index: 0,
            line: FINDING_LINE,
            col: 2,
            reason: ConstantParameterReason::IdenticalArgument,
            evidence: None,
            value: None,
            optional: false,
            has_default: false,
            condition_reads: 0,
            call_site_count: 3,
            inspected_call_sites: vec![],
            explanation: String::new(),
        }));
}

fn add_unused_return_key(results: &mut AnalysisResults, path: PathBuf) {
    use fallow_types::results::{UnusedReturnKey, UnusedReturnKeyFinding};
    let mut finding = UnusedReturnKeyFinding::with_actions(UnusedReturnKey {
        path,
        function_name: "make".into(),
        key_name: "16".into(),
        line: FINDING_LINE,
        col: 2,
    });
    finding.spelling = Some("0x10".into());
    results.unused_return_keys.push(finding);
}

fn add_unused_argument_key(results: &mut AnalysisResults, path: PathBuf) {
    use fallow_types::results::{UnusedArgumentKey, UnusedArgumentKeyFinding};
    results
        .unused_argument_keys
        .push(UnusedArgumentKeyFinding::with_actions(UnusedArgumentKey {
            path,
            function_name: "describe".into(),
            parameter_name: Some("input".into()),
            parameter_index: 0,
            key_name: "source".into(),
            line: FINDING_LINE,
            col: 2,
            call_site_count: 2,
            argument_field_count: 2,
            argument_fields: vec![],
        }));
}

fn slot_finding(
    path: PathBuf,
    line: u32,
    col: u32,
) -> fallow_types::results::AbsentComponentSlotFinding {
    fallow_types::results::AbsentComponentSlotFinding::with_actions(
        fallow_types::results::AbsentComponentSlot::new(
            path,
            "Notice".to_string(),
            "footer".to_string(),
            vec![fallow_types::results::ComponentSlotOutletSite {
                line,
                col,
                has_fallback: true,
            }],
            Vec::new(),
        ),
    )
}

fn add_absent_component_slot(results: &mut AnalysisResults, path: PathBuf) {
    results
        .absent_component_slots
        .push(slot_finding(path, FINDING_LINE, 2));
}

fn add_absent_component_listener(results: &mut AnalysisResults, path: PathBuf) {
    results.absent_component_listeners.push(
        fallow_types::results::AbsentComponentListenerFinding::with_actions(
            fallow_types::results::AbsentComponentListener::new(
                path,
                "Notice".to_string(),
                "reset".to_string(),
                (FINDING_LINE, 2),
                Vec::new(),
            ),
        ),
    );
}

fn add_namespace_escape(results: &mut AnalysisResults, path: PathBuf) {
    results
        .namespace_escapes
        .push(NamespaceEscapeFinding::with_actions(NamespaceEscape {
            module: path.with_file_name("formats.ts"),
            path,
            line: FINDING_LINE,
            col: 12,
            local_name: "Formats".to_string(),
            hidden_exports: 1,
            reason: NamespaceEscapeReason::WholeObjectUse,
        }));
}

fn add_test_only_export(results: &mut AnalysisResults, path: PathBuf) {
    let importers =
        TestImporters::from_files(vec![path.with_file_name("app.test.ts")]).expect("one importer");
    results
        .test_only_exports
        .push(TestOnlyExportFinding::with_actions(TestOnlyExport {
            path,
            export_name: "seam".to_string(),
            is_type_only: false,
            line: FINDING_LINE,
            col: 17,
            test_importers: importers,
            colocated_only: true,
        }));
}

fn add_low_signal_test(results: &mut AnalysisResults, path: PathBuf) {
    results
        .low_signal_tests
        .push(LowSignalTestFinding::with_actions(LowSignalTest {
            path,
            line: FINDING_LINE,
            col: 2,
            category: LowSignalTestCategory::Smoke,
            evidence: "no assertion".to_string(),
            title_path: vec![],
            test_id: None,
            table_row: None,
        }));
}

fn add_missing_unique_constraint(results: &mut AnalysisResults, path: PathBuf) {
    results
        .missing_unique_constraints
        .push(MissingUniqueConstraintFinding::with_actions(
            MissingUniqueConstraint {
                schema_path: path.clone(),
                path,
                line: FINDING_LINE,
                col: 10,
                check_line: 1,
                model: "User".to_string(),
                table: "users".to_string(),
                fields: vec!["email".to_string()],
                null_fields: vec![],
                schema_line: 1,
            },
        ));
}

fn add_security_sink(results: &mut AnalysisResults, path: PathBuf) {
    results.security_findings.push(SecurityFinding {
        finding_id: String::new(),
        stable_finding_id: None,
        stable_group_id: None,
        stable_id_input: None,
        candidate: SecurityCandidate::default(),
        taint_flow: None,
        attack_surface: None,
        kind: SecurityFindingKind::TaintedSink,
        category: Some("dangerous-html".to_string()),
        cwe: Some(79),
        path,
        line: FINDING_LINE,
        col: 2,
        evidence: "sink".to_string(),
        source_backed: false,
        source_read: None,
        severity: SecuritySeverity::Low,
        trace: vec![],
        actions: vec![],
        dead_code: None,
        reachability: None,
        runtime: None,
    });
}

/// The `fallow-ignore-next-line` actions of the response for one request, with
/// the one edit of each.
fn line_actions(
    results: &AnalysisResults,
    path: &Path,
    cursor_line: u32,
    buffer: &str,
) -> Vec<(CodeAction, TextEdit)> {
    let root = path.parent().expect("root");
    let uri = Uri::from_file_path(path).expect("uri");
    let lines: Vec<&str> = buffer.lines().collect();
    let cursor = Range {
        start: Position::new(cursor_line, 0),
        end: Position::new(cursor_line, 0),
    };
    let input = CodeActionInput::new(
        results,
        Some(root),
        path,
        &uri,
        &cursor,
        DocumentText::new(buffer, &lines),
    )
    .with_current_source(buffer);
    build_code_action_response(input)
        .unwrap_or_default()
        .into_iter()
        .map(|action| {
            let CodeActionOrCommand::CodeAction(action) = action else {
                panic!("code action");
            };
            let changes = action.edit.clone().expect("edit").changes.expect("changes");
            assert_eq!(changes.len(), 1);
            let [edit] = changes[&uri].as_slice() else {
                panic!("one edit");
            };
            let edit = edit.clone();
            (action, edit)
        })
        .filter(|(_, edit)| edit.new_text.contains("fallow-ignore-next-line"))
        .collect()
}

/// The comment that the action of `case` inserts. A slot is in markup, where a
/// `//` comment is visible text.
fn comment(case: &Case, indent: &str) -> String {
    let token = case.token;
    if token == "absent-component-slot" {
        format!("{indent}<!-- fallow-ignore-next-line {token} -->\n")
    } else {
        format!("{indent}// fallow-ignore-next-line {token}\n")
    }
}

#[test]
fn each_rule_inserts_its_comment_above_the_line_of_the_finding() {
    let finding_index = FINDING_LINE - 1;
    for case in &CASES {
        let token = case.token;
        let project = tempfile::tempdir().expect("project");
        let path = project.path().join("app.ts");
        std::fs::write(&path, case.source).expect("source");
        let mut results = AnalysisResults::default();
        (case.add)(&mut results, path.clone());

        let actions = line_actions(&results, &path, finding_index, case.source);
        assert_eq!(actions.len(), 1, "{token}");
        let (action, edit) = &actions[0];
        assert_eq!(action.title, case.title);
        assert_eq!(action.kind, Some(CodeActionKind::QUICKFIX), "{token}");
        assert_eq!(
            action.diagnostics.as_ref().map(Vec::len),
            Some(1),
            "{token}"
        );
        let start = Position::new(finding_index, 0);
        assert_eq!(edit.range, Range { start, end: start }, "{token}");
        assert_eq!(edit.new_text, comment(case, case.indent));

        for line in [finding_index - 1, finding_index + 1] {
            let actions = line_actions(&results, &path, line, case.source);
            assert!(actions.is_empty(), "{token}: cursor on line {line}");
        }

        let other = project.path().join("other.ts");
        std::fs::write(&other, case.source).expect("other source");
        let actions = line_actions(&results, &other, finding_index, case.source);
        assert!(actions.is_empty(), "{token}: other file");

        let unsaved = format!("{}// unsaved\n", case.source);
        let actions = line_actions(&results, &path, finding_index, &unsaved);
        assert_eq!(
            actions.is_empty(),
            case.reads_saved_file,
            "{token}: unsaved buffer"
        );

        if let Some(moved) = case.moved_anchor {
            std::fs::write(&path, moved).expect("moved source");
            let actions = line_actions(&results, &path, finding_index, moved);
            assert!(actions.is_empty(), "{token}: moved anchor");
        }
    }
}

#[test]
fn one_response_offers_the_rules_in_a_fixed_order() {
    let source =
        "type Props = {\n  highlight, compact, Formats, seam, 0x10, source <slot reset\n};\n";
    let project = tempfile::tempdir().expect("project");
    let path = project.path().join("app.ts");
    std::fs::write(&path, source).expect("source");
    let mut results = AnalysisResults::default();
    for case in CASES.iter().rev() {
        (case.add)(&mut results, path.clone());
    }
    results.absent_component_props[0].prop.col = 2;
    results.constant_parameters[0].parameter.col = 13;
    results.unused_return_keys[0].key.col = 37;
    results.unused_argument_keys[0].key.col = 43;
    results.absent_component_slots[0].slot.col = 50;
    results.absent_component_listeners[0].listener.col = 56;

    let comments: Vec<String> = line_actions(&results, &path, FINDING_LINE - 1, source)
        .into_iter()
        .map(|(_, edit)| edit.new_text)
        .collect();
    let expected: Vec<String> = CASES.iter().map(|case| comment(case, "  ")).collect();
    assert_eq!(comments, expected);
}
