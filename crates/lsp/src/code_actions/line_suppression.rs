//! The one builder for `// fallow-ignore-next-line` edits.
//!
//! Each rule supplies its findings, the title of the action and its own check
//! of the anchor line. The document check, the cursor check, the indentation
//! and the edit are the same for each rule.

use std::path::Path;

use fallow_types::rules::Rule;
use ls_types::{
    CodeAction, CodeActionKind, CodeActionOrCommand, Diagnostic, Position, Range, TextEdit, Uri,
    WorkspaceEdit,
};

/// A document whose buffer has the content of the saved file.
///
/// The line of a finding comes from the saved file, so an unsaved buffer must
/// wait for save and analysis.
pub(super) struct SavedDocument<'a> {
    path: &'a Path,
    uri: &'a Uri,
    cursor: &'a Range,
    lines: Vec<&'a str>,
}

/// The line that a finding reports.
pub(super) struct AnchorLine<'a> {
    pub path: &'a Path,
    pub lines: &'a [&'a str],
    /// The zero-based index of the line.
    pub index: usize,
    pub content: &'a str,
}

/// The comment form that the anchor line accepts.
#[derive(Clone, Copy)]
enum CommentSyntax {
    Script,
    Markup,
}

/// The text and the linked diagnostic of one suppression action.
pub(super) struct Suppression {
    pub title: String,
    pub diagnostic: Diagnostic,
}

impl<'a> SavedDocument<'a> {
    /// Read the saved file. Return `None` when the file is missing or when
    /// the buffer has other content.
    pub(super) fn open(
        path: &'a Path,
        uri: &'a Uri,
        cursor: &'a Range,
        live_source: &'a str,
    ) -> Option<Self> {
        let saved = crate::position::read_document_text(path)?;
        (saved == live_source).then(|| Self {
            path,
            uri,
            cursor,
            lines: live_source.lines().collect(),
        })
    }

    /// Offer one action for each finding under the cursor that `describe`
    /// accepts. `position` gives the file and the one-based line of a finding.
    pub(super) fn suppress_lines<'f, F>(
        &self,
        rule: Rule,
        findings: &'f [F],
        position: impl Fn(&'f F) -> (&'f Path, u32),
        describe: impl FnMut(&'f F, &AnchorLine<'_>) -> Option<Suppression>,
    ) -> Vec<CodeActionOrCommand> {
        self.suppress_lines_in(CommentSyntax::Script, rule, findings, position, describe)
    }

    /// The same as [`Self::suppress_lines`] for findings in markup, where a
    /// `//` comment is visible text.
    pub(super) fn suppress_markup_lines<'f, F>(
        &self,
        rule: Rule,
        findings: &'f [F],
        position: impl Fn(&'f F) -> (&'f Path, u32),
        describe: impl FnMut(&'f F, &AnchorLine<'_>) -> Option<Suppression>,
    ) -> Vec<CodeActionOrCommand> {
        self.suppress_lines_in(CommentSyntax::Markup, rule, findings, position, describe)
    }

    fn suppress_lines_in<'f, F>(
        &self,
        syntax: CommentSyntax,
        rule: Rule,
        findings: &'f [F],
        position: impl Fn(&'f F) -> (&'f Path, u32),
        mut describe: impl FnMut(&'f F, &AnchorLine<'_>) -> Option<Suppression>,
    ) -> Vec<CodeActionOrCommand> {
        let Some(token) = rule.descriptor().suppress_token() else {
            return Vec::new();
        };
        findings
            .iter()
            .filter_map(|finding| {
                let (path, line) = position(finding);
                let line = line.saturating_sub(1);
                if path != self.path || !cursor_covers(self.cursor, line) {
                    return None;
                }
                let index = line as usize;
                let content = self.lines.get(index)?;
                let anchor = AnchorLine {
                    path: self.path,
                    lines: &self.lines,
                    index,
                    content,
                };
                let suppression = describe(finding, &anchor)?;
                Some(suppress_next_line_in(
                    syntax,
                    self.uri,
                    line,
                    content,
                    token,
                    suppression,
                ))
            })
            .collect()
    }
}

/// Whether the zero-based `line` is in the range of the request.
pub(super) const fn cursor_covers(cursor: &Range, line: u32) -> bool {
    line >= cursor.start.line && line <= cursor.end.line
}

/// Insert a `fallow-ignore-next-line` comment above the zero-based `line`,
/// with the indentation of `content`.
pub(super) fn suppress_next_line(
    uri: &Uri,
    line: u32,
    content: &str,
    token: &str,
    suppression: Suppression,
) -> CodeActionOrCommand {
    suppress_next_line_in(
        CommentSyntax::Script,
        uri,
        line,
        content,
        token,
        suppression,
    )
}

fn suppress_next_line_in(
    syntax: CommentSyntax,
    uri: &Uri,
    line: u32,
    content: &str,
    token: &str,
    suppression: Suppression,
) -> CodeActionOrCommand {
    let indent: String = content.chars().take_while(|c| c.is_whitespace()).collect();
    insert_comment(
        uri,
        line,
        match syntax {
            CommentSyntax::Script => format!("{indent}// fallow-ignore-next-line {token}\n"),
            CommentSyntax::Markup => {
                format!("{indent}<!-- fallow-ignore-next-line {token} -->\n")
            }
        },
        suppression,
    )
}

/// Insert `comment` at the start of the zero-based `line` as a quick fix.
#[expect(
    clippy::disallowed_types,
    reason = "ls_types WorkspaceEdit.changes uses std HashMap"
)]
pub(super) fn insert_comment(
    uri: &Uri,
    line: u32,
    comment: String,
    suppression: Suppression,
) -> CodeActionOrCommand {
    let position = Position { line, character: 0 };
    let edit = TextEdit {
        range: Range {
            start: position,
            end: position,
        },
        new_text: comment,
    };
    let changes = std::collections::HashMap::from([(uri.clone(), vec![edit])]);
    CodeActionOrCommand::CodeAction(CodeAction {
        title: suppression.title,
        kind: Some(CodeActionKind::QUICKFIX),
        diagnostics: Some(vec![suppression.diagnostic]),
        edit: Some(WorkspaceEdit {
            changes: Some(changes),
            ..Default::default()
        }),
        ..Default::default()
    })
}

#[cfg(test)]
#[path = "line_suppression_tests.rs"]
mod tests;
