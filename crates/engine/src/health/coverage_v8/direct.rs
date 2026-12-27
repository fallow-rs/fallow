//! Reuse the Istanbul locations of a direct script across all its dumps.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use oxc_allocator::{Allocator, CloneIn, Dummy};
use oxc_ast::ast::{ClassBody, ClassElement, PropertyKey};
use oxc_ast::builder::AstBuilder;
use oxc_ast_visit::{VisitMut, walk_mut};
use oxc_coverage_instrument::{
    FileCoverage, InstrumentOptions, instrument_program, v8_to_istanbul,
};
use oxc_coverage_v8::{ClassMemberSpans, apply_v8_coverage_with_class_members};
use oxc_span::{GetSpan, SourceType, Span};
use rustc_hash::FxHashMap;

use super::{Run, add_counts, executed_source_matches, read_source, shift_first_line_columns};

/// V8 includes the byte order mark in CommonJS offsets and omits it in
/// ES modules. Both use the same positions in the source without the mark.
pub(super) fn offset(run: &Run, len: u32, has_bom: bool) -> Option<u32> {
    if executed_source_matches(&run.functions, len, &run.url) {
        Some(0)
    } else if has_bom && executed_source_matches(&run.functions, len.saturating_add(1), &run.url) {
        Some(1)
    } else {
        None
    }
}

pub(super) fn convert_file(path: &Path, runs: &[Arc<Run>]) -> Option<FileCoverage> {
    let text = read_source(path)?;
    let source = text.strip_prefix('\u{FEFF}').unwrap_or(&text);
    let has_bom = source.len() != text.len();
    let len = u32::try_from(source.encode_utf16().count()).unwrap_or(u32::MAX);
    let views: Vec<_> = runs
        .iter()
        .filter_map(|run| Some((run.functions.as_slice(), offset(run, len, has_bom)?)))
        .collect();
    let filename = path.to_string_lossy();
    let (&(first, start), rest) = views.split_first()?;
    let mut total = if rest.is_empty() {
        v8_to_istanbul(source, &filename, first, start).ok()?
    } else {
        // Health uses only statement and function counts. The V8 converter
        // keeps the class spans private, so collect them on the same AST.
        let (mut current, members) = if views.iter().any(|(functions, _)| {
            functions.iter().any(|function| {
                matches!(
                    function.function_name.as_str(),
                    "<static_initializer>" | "<instance_members_initializer>"
                )
            })
        }) {
            class_template(source, &filename)?
        } else {
            (
                v8_to_istanbul(source, &filename, &[], 0).ok()?,
                ClassMemberSpans::default(),
            )
        };
        current.branch_map.clear();
        current.b.clear();
        let mut total = current.clone();
        for (functions, start) in views {
            apply_v8_coverage_with_class_members(
                &mut current,
                source,
                functions,
                start,
                &BTreeMap::new(),
                &members,
            );
            add_counts(&mut total, &current);
        }
        total
    };
    if has_bom {
        shift_first_line_columns(&mut total);
    }
    Some(total)
}

fn class_template(source: &str, filename: &str) -> Option<(FileCoverage, ClassMemberSpans)> {
    let path = filename.split(['?', '#']).next().unwrap_or(filename);
    let source_type = SourceType::from_path(path).unwrap_or_default();
    crate::import_bindings::parse_program(source, source_type, |program| {
        let allocator = Allocator::default();
        let mut program = program.clone_in(&allocator);
        let mut visitor = Members {
            allocator: &allocator,
            source,
            private_names: FxHashMap::default(),
            spans: ClassMemberSpans::default(),
        };
        visitor.visit_program(&mut program);
        let scoping = oxc_semantic::SemanticBuilder::new()
            .build(&program)
            .semantic
            .into_scoping();
        let result = instrument_program(
            &allocator,
            &mut program,
            scoping,
            source,
            filename,
            &InstrumentOptions::default(),
        )
        .ok()?;
        let mut coverage = result.coverage_map;
        visitor.restore_private_methods(&mut coverage);
        Some((coverage, visitor.spans))
    })?
}

// V8 can assign the same range to both class initializers. Oxc needs the
// field spans to tell which initializer ran each statement.
struct Members<'a> {
    allocator: &'a Allocator,
    source: &'a str,
    private_names: FxHashMap<&'a str, String>,
    spans: ClassMemberSpans,
}

impl Members<'_> {
    fn restore_private_methods(&self, coverage: &mut FileCoverage) {
        for entry in coverage.fn_map.values_mut() {
            if entry.decl.start.line != 1 || entry.decl.start.column != 0 {
                continue;
            }
            // Oxc prefixes a getter or setter with `get ` or `set `.
            let key = entry.name.rsplit(' ').next().unwrap_or_default();
            if let Some(name) = self.private_names.get(key) {
                let width = u32::try_from(key.encode_utf16().count()).unwrap_or(u32::MAX);
                entry.decl.start.line = entry.decl.end.line;
                entry.decl.start.column = entry.decl.end.column.saturating_sub(width);
                entry
                    .name
                    .replace_range(entry.name.len() - key.len().., name);
            }
        }
    }
}

impl<'a> VisitMut<'a> for Members<'a> {
    fn visit_class_body(&mut self, body: &mut ClassBody<'a>) {
        // An ignored declaration can pass a pending skip to a class in a
        // destructuring default. V8 exempts the private method from that
        // skip. An empty field consumes it without a statement counter.
        if let Some(index) = body.body.iter().position(|element| {
            matches!(element, ClassElement::MethodDefinition(method)
                if matches!(method.key, PropertyKey::PrivateIdentifier(_)))
        }) {
            body.body.insert(
                index,
                ClassElement::PropertyDefinition(Dummy::dummy(self.allocator)),
            );
        }
        walk_mut::walk_class_body(self, body);
    }

    fn visit_class_element(&mut self, element: &mut ClassElement<'a>) {
        let (is_static, key, value) = match element {
            ClassElement::PropertyDefinition(field) => (
                field.r#static,
                field.computed.then(|| field.key.span()),
                field.value.as_ref().map(GetSpan::span),
            ),
            ClassElement::AccessorProperty(field) => (
                field.r#static,
                field.computed.then(|| field.key.span()),
                field.value.as_ref().map(GetSpan::span),
            ),
            ClassElement::MethodDefinition(method) => {
                // V8 records private methods even under an ignore pragma.
                // Istanbul needs a public key to record the method. No
                // pragma can precede offset zero on this temporary AST.
                if let PropertyKey::PrivateIdentifier(id) = &method.key {
                    let key = id.span.source_text(self.source);
                    self.private_names.insert(key, format!("#{}", id.name));
                    method.key = PropertyKey::new_static_identifier(
                        Span::new(0, id.span.end),
                        key,
                        &AstBuilder::new(self.allocator),
                    );
                    method.span.start = 0;
                }
                (
                    method.r#static,
                    method.computed.then(|| method.key.span()),
                    None,
                )
            }
            ClassElement::StaticBlock(block) => (true, None, Some(block.span)),
            ClassElement::TSIndexSignature(_) => (false, None, None),
        };
        if let Some(span) = key {
            self.spans.computed_keys.push((span.start, span.end));
        }
        if let Some(span) = value {
            let members = if is_static {
                &mut self.spans.static_members
            } else {
                &mut self.spans.instance_members
            };
            members.push((span.start, span.end));
        }
        walk_mut::walk_class_element(self, element);
    }
}
