//! Reuse the Istanbul locations of a direct script across all its dumps.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use oxc_ast::ast::ClassElement;
use oxc_ast_visit::{Visit, walk};
use oxc_coverage_instrument::{FileCoverage, v8_to_istanbul};
use oxc_coverage_v8::{ClassMemberSpans, apply_v8_coverage_with_class_members};
use oxc_span::{GetSpan, SourceType};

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
    let coverage = v8_to_istanbul(source, filename, &[], 0).ok()?;
    let path = filename.split(['?', '#']).next().unwrap_or(filename);
    let source_type = SourceType::from_path(path).unwrap_or_default();
    let spans = crate::import_bindings::parse_program(source, source_type, |program| {
        let mut visitor = Members {
            spans: ClassMemberSpans::default(),
        };
        visitor.visit_program(program);
        visitor.spans
    })?;
    Some((coverage, spans))
}

// V8 can assign the same range to both class initializers. Oxc needs the
// field spans to tell which initializer ran each statement.
struct Members {
    spans: ClassMemberSpans,
}

impl<'a> Visit<'a> for Members {
    fn visit_class_element(&mut self, element: &ClassElement<'a>) {
        let (is_static, key, value) = match element {
            ClassElement::PropertyDefinition(field) => (
                field.r#static,
                field.key.is_computed().then(|| field.key.span()),
                field.value.as_ref().map(GetSpan::span),
            ),
            ClassElement::AccessorProperty(field) => (
                field.r#static,
                field.key.is_computed().then(|| field.key.span()),
                field.value.as_ref().map(GetSpan::span),
            ),
            ClassElement::MethodDefinition(method) => (
                method.r#static,
                method.key.is_computed().then(|| method.key.span()),
                None,
            ),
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
        walk::walk_class_element(self, element);
    }
}
