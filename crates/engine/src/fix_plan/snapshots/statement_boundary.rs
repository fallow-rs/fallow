//! Statement boundaries around a removed top-level statement.
//!
//! A statement with no `;` ends at a line break only when the next token
//! cannot continue it (automatic semicolon insertion). When a removed
//! statement was that next token, the following kept statement can join the
//! one above: `const names = ["n1"]` followed by `[1, 0].forEach(f)` reads as
//! `["n1"][1, 0].forEach(f)`. An empty statement is always valid here, so the
//! plan puts a `;` in front of such a statement.

use std::path::Path;

use oxc_ast::ast::{Declaration, ExportDefaultDeclarationKind, Program, Statement};
use oxc_span::GetSpan;

use super::SourceEdit;
use crate::fix_plan::class_members::boundary::{next_token_start, starts_a_continuation};
use crate::source_edits::script_blocks;

/// `edits` with a `;` in front of each kept statement that would join the
/// kept statement above it. `edits` must be sorted by start and must not
/// overlap. The result has the same order.
pub(super) fn separate_statements(
    path: &Path,
    content: &str,
    mut edits: Vec<SourceEdit>,
) -> Vec<SourceEdit> {
    // Only a deletion in front of such a token can join two statements, so
    // most files need no parse here.
    let can_join = edits.iter().any(|edit| {
        edit.is_deletion()
            && next_token_start(content.as_bytes(), edit.end)
                .is_some_and(|token| starts_a_continuation(&content[token..]))
    });
    if !can_join {
        return edits;
    }
    for start in joined_statement_starts(path, content, &edits) {
        let position = edits.partition_point(|edit| edit.start < start);
        edits.insert(
            position,
            SourceEdit {
                start,
                end: start,
                replacement: ";".to_owned(),
            },
        );
    }
    edits
}

/// The start of each kept statement that `edits` would join to the kept
/// statement above it.
fn joined_statement_starts(path: &Path, content: &str, edits: &[SourceEdit]) -> Vec<usize> {
    let mut starts = Vec::new();
    for block in script_blocks(path, content).unwrap_or_default() {
        let text = block.text.as_ref();
        let found = fallow_extract::parse_bounded(text, || {
            let allocator = oxc_allocator::Allocator::default();
            let parsed = oxc_parser::Parser::new(&allocator, text, block.source_type).parse();
            joined_in_program(&parsed.program, text, block.offset as usize, edits)
        });
        starts.extend(found.into_iter().flatten());
    }
    starts
}

fn joined_in_program(
    program: &Program<'_>,
    text: &str,
    offset: usize,
    edits: &[SourceEdit],
) -> Vec<usize> {
    let mut starts = Vec::new();
    // Whether the last kept statement needs the line break after it.
    let mut is_open = false;
    let mut follows_removal = false;
    let directives = program
        .directives
        .iter()
        .map(|directive| (directive.span, true));
    let statements = program
        .body
        .iter()
        .map(|statement| (statement.span(), !ends_with_a_block(statement)));
    for (span, can_continue) in directives.chain(statements) {
        let range = offset + span.start as usize..offset + span.end as usize;
        let is_removed = edits
            .iter()
            .any(|edit| edit.is_deletion() && edit.start <= range.start && range.end <= edit.end);
        if is_removed {
            follows_removal = true;
            continue;
        }
        let statement = &text[span.start as usize..span.end as usize];
        if follows_removal && is_open && starts_a_continuation(statement) {
            starts.push(range.start);
        }
        is_open = can_continue && !statement.ends_with(';');
        follows_removal = false;
    }
    starts
}

/// True for a statement that ends with the `}` of its own block, so no token
/// can continue it.
fn ends_with_a_block(statement: &Statement<'_>) -> bool {
    match statement {
        Statement::BlockStatement(_)
        | Statement::SwitchStatement(_)
        | Statement::TryStatement(_) => true,
        Statement::ExportDeclaration(export) => declares_a_block(&export.declaration),
        Statement::ExportDefaultDeclaration(export) => matches!(
            export.declaration,
            ExportDefaultDeclarationKind::FunctionDeclaration(_)
                | ExportDefaultDeclarationKind::ClassDeclaration(_)
                | ExportDefaultDeclarationKind::TSInterfaceDeclaration(_)
        ),
        other => other.as_declaration().is_some_and(declares_a_block),
    }
}

fn declares_a_block(declaration: &Declaration<'_>) -> bool {
    match declaration {
        Declaration::FunctionDeclaration(function) => function.body.is_some(),
        Declaration::ClassDeclaration(_)
        | Declaration::TSInterfaceDeclaration(_)
        | Declaration::TSEnumDeclaration(_) => true,
        _ => false,
    }
}
