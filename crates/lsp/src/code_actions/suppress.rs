//! Suppress code actions for security candidates (issue #891).
//!
//! Security findings are CANDIDATES, not confirmed bugs, so the actions are
//! framed as "dismiss a candidate", never "fix" / "ignore" / "silence". Both
//! actions are ADDITIVE (they insert a `// fallow-ignore-*` comment), unlike the
//! destructive remove/delete actions in `quick_fix.rs`, so re-validation only
//! confirms the anchor line still exists rather than re-parsing a declaration.
//!
//! The default (first) action is line-level, the conservative scope: it
//! dismisses exactly the candidate the user looked at. A file-level action
//! follows, clearly labeled, deduped to one per kind.

#[expect(
    clippy::disallowed_types,
    reason = "ls_types WorkspaceEdit.changes is a std HashMap"
)]
use std::collections::HashMap;
use std::path::Path;

use ls_types::*;
use rustc_hash::FxHashSet;

use fallow_api::EditorAnalysisResults as AnalysisResults;
use fallow_api::editor_results::SecurityFindingKind;

use crate::diagnostics::security::{security_diagnostic, security_label, security_token};
use crate::position::PositionMapper;

/// Build suppress code actions for security candidates under the cursor.
///
/// A file-level `// fallow-ignore-file <token>` dismissal is offered once per
/// distinct kind (both kinds honor file-level suppression). A line-level
/// `// fallow-ignore-next-line <token>` dismissal is offered ONLY for
/// `TaintedSink`: the `ClientServerLeak` detector honors only file-level
/// suppression (`analyze/security/mod.rs`), so a line-level marker would be a
/// dead no-op for it (the squiggle would reappear on the next analysis pass).
/// `TaintedSink` honors both (`analyze/security/tainted_sink.rs`).
#[derive(Clone, Copy)]
pub struct SuppressSecurityActionInput<'a> {
    pub results: &'a AnalysisResults,
    pub file_path: &'a Path,
    pub uri: &'a Uri,
    pub cursor_range: &'a Range,
    pub file_lines: &'a [&'a str],
}

impl<'a> SuppressSecurityActionInput<'a> {
    #[must_use]
    pub const fn new(
        results: &'a AnalysisResults,
        file_path: &'a Path,
        uri: &'a Uri,
        cursor_range: &'a Range,
        file_lines: &'a [&'a str],
    ) -> Self {
        Self {
            results,
            file_path,
            uri,
            cursor_range,
            file_lines,
        }
    }
}

pub fn build_suppress_security_actions(
    input: SuppressSecurityActionInput<'_>,
) -> Vec<CodeActionOrCommand> {
    let SuppressSecurityActionInput {
        results,
        file_path,
        uri,
        cursor_range,
        file_lines,
    } = input;
    let mut actions = Vec::new();
    let mut file_level_tokens: FxHashSet<&'static str> = FxHashSet::default();
    let mut position_mapper = PositionMapper::default();

    for finding in &results.security_findings {
        if finding.path != file_path {
            continue;
        }

        let finding_line = finding.line.saturating_sub(1);
        if finding_line < cursor_range.start.line || finding_line > cursor_range.end.line {
            continue;
        }

        // Additive insert: only confirm the anchor line still exists in the
        // live buffer (the destructive-edit re-validation in `quick_fix.rs` is
        // not needed because we never overwrite user text).
        let Some(line_content) = file_lines.get(finding_line as usize).copied() else {
            continue;
        };

        let token = security_token(finding.kind);
        let label = security_label(finding);
        let linked = security_diagnostic(finding, &mut position_mapper);

        // Line-level: only for TaintedSink (the only kind whose detector honors
        // line-level suppression). Match the anchor's indentation so the
        // inserted comment sits flush with the code it suppresses.
        if matches!(finding.kind, SecurityFindingKind::TaintedSink) {
            let indent: String = line_content
                .chars()
                .take_while(|c| c.is_whitespace())
                .collect();
            actions.push(suppress_action(
                format!("Dismiss this security candidate on this line ({label})"),
                uri,
                insert_before(
                    finding_line,
                    format!("{indent}// fallow-ignore-next-line {token}\n"),
                ),
                linked.clone(),
            ));
        }

        // File-level: one per distinct kind, inserted at the top of the file.
        // Both kinds honor file-level suppression.
        if file_level_tokens.insert(token) {
            actions.push(suppress_action(
                format!("Dismiss this security candidate type in this file ({label})"),
                uri,
                insert_before(
                    file_comment_line(file_lines),
                    format!("// fallow-ignore-file {token}\n"),
                ),
                linked,
            ));
        }
    }

    actions
}

#[cfg(test)]
fn build_suppress_security_actions_for_test(
    results: &AnalysisResults,
    file_path: &Path,
    uri: &Uri,
    cursor_range: &Range,
    file_lines: &[&str],
) -> Vec<CodeActionOrCommand> {
    build_suppress_security_actions(SuppressSecurityActionInput::new(
        results,
        file_path,
        uri,
        cursor_range,
        file_lines,
    ))
}

/// The line for a file-level suppression comment: below a hashbang, because
/// Node.js and the shell read a hashbang only on the first line.
fn file_comment_line(file_lines: &[&str]) -> u32 {
    u32::from(
        file_lines
            .first()
            .is_some_and(|line| line.starts_with("#!")),
    )
}

/// A zero-width insertion `TextEdit` at the start of `line`.
fn insert_before(line: u32, new_text: String) -> TextEdit {
    TextEdit {
        range: Range {
            start: Position { line, character: 0 },
            end: Position { line, character: 0 },
        },
        new_text,
    }
}

/// Wrap a single insertion edit + its linked diagnostic into a quick-fix action.
#[expect(
    clippy::disallowed_types,
    reason = "ls_types WorkspaceEdit.changes is a std HashMap"
)]
fn suppress_action(
    title: String,
    uri: &Uri,
    edit: TextEdit,
    linked: Diagnostic,
) -> CodeActionOrCommand {
    let mut changes = HashMap::new();
    changes.insert(uri.clone(), vec![edit]);
    CodeActionOrCommand::CodeAction(CodeAction {
        title,
        kind: Some(CodeActionKind::QUICKFIX),
        edit: Some(WorkspaceEdit {
            changes: Some(changes),
            ..Default::default()
        }),
        diagnostics: Some(vec![linked]),
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    use fallow_api::editor_results::{SecurityFinding, SecurityFindingKind, SecuritySeverity};

    fn test_root() -> PathBuf {
        if cfg!(windows) {
            PathBuf::from("C:\\project")
        } else {
            PathBuf::from("/project")
        }
    }

    fn sink(path: PathBuf, line: u32) -> SecurityFinding {
        SecurityFinding {
            finding_id: String::new(),
            stable_finding_id: None,
            stable_group_id: None,
            stable_id_input: None,
            candidate: fallow_api::editor_results::SecurityCandidate::default(),
            taint_flow: None,
            attack_surface: None,
            kind: SecurityFindingKind::TaintedSink,
            category: Some("dangerous-html".to_string()),
            cwe: Some(79),
            path,
            line,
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
        }
    }

    fn leak(path: PathBuf, line: u32) -> SecurityFinding {
        SecurityFinding {
            finding_id: String::new(),
            stable_finding_id: None,
            stable_group_id: None,
            stable_id_input: None,
            candidate: fallow_api::editor_results::SecurityCandidate::default(),
            taint_flow: None,
            attack_surface: None,
            kind: SecurityFindingKind::ClientServerLeak,
            category: None,
            cwe: None,
            path,
            line,
            col: 0,
            evidence: "leak".to_string(),
            source_backed: false,
            source_read: None,
            severity: SecuritySeverity::Low,
            trace: vec![],
            actions: vec![],
            dead_code: None,
            reachability: None,
            runtime: None,
        }
    }

    fn action_titles(actions: &[CodeActionOrCommand]) -> Vec<String> {
        actions
            .iter()
            .map(|a| match a {
                CodeActionOrCommand::CodeAction(action) => action.title.clone(),
                CodeActionOrCommand::Command(cmd) => cmd.title.clone(),
            })
            .collect()
    }

    fn first_edit_text(action: &CodeActionOrCommand) -> String {
        let CodeActionOrCommand::CodeAction(action) = action else {
            panic!("expected a CodeAction");
        };
        let changes = action
            .edit
            .as_ref()
            .and_then(|e| e.changes.as_ref())
            .expect("edit has changes");
        changes.values().next().unwrap()[0].new_text.clone()
    }

    #[test]
    fn offers_line_and_file_suppress_for_candidate_under_cursor() {
        let root = test_root();
        let path = root.join("src/render.ts");
        let uri = Uri::from_file_path(&path).unwrap();
        let mut results = AnalysisResults::default();
        results.security_findings.push(sink(path.clone(), 3));
        let file_lines = vec!["line1", "line2", "  doRender();", "line4"];
        let cursor = Range {
            start: Position {
                line: 2,
                character: 0,
            },
            end: Position {
                line: 2,
                character: 0,
            },
        };

        let actions =
            build_suppress_security_actions_for_test(&results, &path, &uri, &cursor, &file_lines);
        let titles = action_titles(&actions);
        assert_eq!(titles.len(), 2);
        assert!(titles[0].contains("Dismiss this security candidate on this line"));
        assert!(titles[1].contains("Dismiss this security candidate type in this file"));
        // Indentation is matched on the line-level insert.
        assert_eq!(
            first_edit_text(&actions[0]),
            "  // fallow-ignore-next-line security-sink\n"
        );
        assert_eq!(
            first_edit_text(&actions[1]),
            "// fallow-ignore-file security-sink\n"
        );
    }

    /// The action inserts its comment above the line of the finding in the
    /// last run. In a buffer with other content, that line holds other code
    /// (#6702).
    #[test]
    fn suppress_actions_need_a_buffer_with_the_content_of_the_run() {
        let root = test_root();
        let path = root.join("src/render.ts");
        let uri = Uri::from_file_path(&path).unwrap();
        let mut results = AnalysisResults::default();
        results.security_findings.push(sink(path.clone(), 3));
        let source = "line1\nline2\n  doRender();\nline4\n";
        let file_lines: Vec<&str> = source.lines().collect();
        let cursor = Range {
            start: Position {
                line: 2,
                character: 0,
            },
            end: Position {
                line: 2,
                character: 0,
            },
        };
        let input = || {
            crate::code_actions::CodeActionInput::new(
                &results,
                Some(root.as_path()),
                &path,
                &uri,
                &cursor,
                crate::code_actions::DocumentText::new(source, &file_lines),
            )
        };

        assert_eq!(
            crate::code_actions::build_code_action_response(input()),
            None
        );
        let actions =
            crate::code_actions::build_code_action_response(input().with_current_source(source))
                .expect("actions for the content of the run");
        assert_eq!(actions.len(), 2);
    }

    #[test]
    fn file_level_action_deduped_per_kind() {
        let root = test_root();
        let path = root.join("src/render.ts");
        let uri = Uri::from_file_path(&path).unwrap();
        let mut results = AnalysisResults::default();
        results.security_findings.push(sink(path.clone(), 2));
        results.security_findings.push(sink(path.clone(), 3));
        let file_lines = vec!["a", "b", "c", "d"];
        let cursor = Range {
            start: Position {
                line: 0,
                character: 0,
            },
            end: Position {
                line: 10,
                character: 0,
            },
        };

        let actions =
            build_suppress_security_actions_for_test(&results, &path, &uri, &cursor, &file_lines);
        // Two line-level (one per finding) + ONE file-level (deduped).
        let file_level = action_titles(&actions)
            .iter()
            .filter(|t| t.contains("type in this file"))
            .count();
        assert_eq!(file_level, 1);
        assert_eq!(actions.len(), 3);
    }

    #[test]
    fn client_server_leak_offers_only_file_level() {
        // ClientServerLeak honors only file-level suppression, so a line-level
        // dismiss would be a dead no-op. Only the file-level action is offered.
        let root = test_root();
        let path = root.join("src/leak.ts");
        let uri = Uri::from_file_path(&path).unwrap();
        let mut results = AnalysisResults::default();
        results.security_findings.push(leak(path.clone(), 1));
        let file_lines = vec!["export { SECRET } from './server';", "b"];
        let cursor = Range {
            start: Position {
                line: 0,
                character: 0,
            },
            end: Position {
                line: 0,
                character: 0,
            },
        };

        let actions =
            build_suppress_security_actions_for_test(&results, &path, &uri, &cursor, &file_lines);
        let titles = action_titles(&actions);
        assert_eq!(titles.len(), 1);
        assert!(titles[0].contains("type in this file"));
        assert!(!titles.iter().any(|t| t.contains("on this line")));
        assert_eq!(
            first_edit_text(&actions[0]),
            "// fallow-ignore-file security-client-server-leak\n"
        );
    }

    #[test]
    fn file_level_action_keeps_a_hashbang_on_the_first_line() {
        let root = test_root();
        let path = root.join("bin/cli.js");
        let uri = Uri::from_file_path(&path).unwrap();
        let mut results = AnalysisResults::default();
        results.security_findings.push(sink(path.clone(), 3));
        let file_lines = vec!["#!/usr/bin/env node", "", "run(input);"];
        let cursor = Range {
            start: Position {
                line: 2,
                character: 0,
            },
            end: Position {
                line: 2,
                character: 0,
            },
        };

        let actions =
            build_suppress_security_actions_for_test(&results, &path, &uri, &cursor, &file_lines);
        let CodeActionOrCommand::CodeAction(file_action) = &actions[1] else {
            panic!("expected a CodeAction");
        };
        let edit = &file_action
            .edit
            .as_ref()
            .and_then(|e| e.changes.as_ref())
            .expect("edit has changes")[&uri][0];
        assert_eq!(edit.new_text, "// fallow-ignore-file security-sink\n");
        assert_eq!(
            edit.range.start,
            Position {
                line: 1,
                character: 0
            }
        );
    }

    fn file_action_line(first_line: &str) -> u32 {
        let root = test_root();
        let path = root.join("bin/cli.js");
        let uri = Uri::from_file_path(&path).unwrap();
        let mut results = AnalysisResults::default();
        results.security_findings.push(leak(path.clone(), 2));
        let file_lines = vec![first_line, "export { SECRET } from './server';"];
        let cursor = Range {
            start: Position {
                line: 1,
                character: 0,
            },
            end: Position {
                line: 1,
                character: 0,
            },
        };
        let actions =
            build_suppress_security_actions_for_test(&results, &path, &uri, &cursor, &file_lines);
        let CodeActionOrCommand::CodeAction(action) = &actions[0] else {
            panic!("expected a CodeAction");
        };
        action
            .edit
            .as_ref()
            .and_then(|e| e.changes.as_ref())
            .expect("edit has changes")[&uri][0]
            .range
            .start
            .line
    }

    #[test]
    fn file_level_action_goes_above_a_first_line_that_is_not_a_hashbang() {
        assert_eq!(file_action_line("# not a hashbang"), 0);
    }

    #[test]
    fn no_actions_outside_cursor_range() {
        let root = test_root();
        let path = root.join("src/render.ts");
        let uri = Uri::from_file_path(&path).unwrap();
        let mut results = AnalysisResults::default();
        results.security_findings.push(sink(path.clone(), 50));
        let file_lines = vec!["a", "b", "c"];
        let cursor = Range {
            start: Position {
                line: 0,
                character: 0,
            },
            end: Position {
                line: 1,
                character: 0,
            },
        };

        let actions =
            build_suppress_security_actions_for_test(&results, &path, &uri, &cursor, &file_lines);
        assert!(actions.is_empty());
    }
}
