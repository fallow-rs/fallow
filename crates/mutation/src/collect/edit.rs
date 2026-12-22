//! Build edits from tokens and byte ranges of the input file.

use oxc_ast::ast::{Expression, LogicalExpression};
use oxc_span::GetSpan;

use super::{Candidate, Edit, EditPart, pair};
use crate::{MutantChange, Operator, slice};

impl From<&'static str> for Edit {
    fn from(text: &'static str) -> Self {
        Self(vec![EditPart::Text(text.into())])
    }
}

impl From<String> for Edit {
    fn from(text: String) -> Self {
        Self(vec![EditPart::Text(text.into())])
    }
}

impl Edit {
    /// A deletion keeps the operand in its original position.
    pub(super) fn keep(span: (u32, u32)) -> Self {
        Self(vec![EditPart::Source(span)])
    }

    /// Render only the part that replaces the region. The emitter copies
    /// any retained operand outside the region directly from the input.
    pub(super) fn render(&self, source: &str, region: (u32, u32)) -> String {
        if let [EditPart::Source((start, end))] = self.0.as_slice()
            && (*end == region.0 || *start == region.1)
        {
            return String::new();
        }
        let mut result = String::new();
        for part in &self.0 {
            match part {
                EditPart::Text(text) => result.push_str(text),
                EditPart::Source(span) => result.push_str(slice(source, *span)),
            }
        }
        result
    }

    pub(super) fn logical(
        it: &LogicalExpression<'_>,
        token: (u32, u32),
        replacement: &'static str,
        wrap: bool,
    ) -> Self {
        let mut edit = Self(Vec::with_capacity(11));
        if wrap {
            edit.0.push(EditPart::Text("(".into()));
        }
        edit.logical_operand(&it.left);
        edit.0.push(EditPart::Source((it.left.span().end, token.0)));
        edit.0.push(EditPart::Text(replacement.into()));
        edit.0
            .push(EditPart::Source((token.1, it.right.span().start)));
        edit.logical_operand(&it.right);
        if wrap {
            edit.0.push(EditPart::Text(")".into()));
        }
        edit
    }

    fn logical_operand(&mut self, operand: &Expression<'_>) {
        let nested = matches!(operand, Expression::LogicalExpression(_));
        if nested {
            self.0.push(EditPart::Text("(".into()));
        }
        self.0.push(EditPart::Source(pair(operand.span())));
        if nested {
            self.0.push(EditPart::Text(")".into()));
        }
    }
}

impl Candidate {
    pub fn new(
        source: &str,
        operator: Operator,
        region: (u32, u32),
        edit: impl Into<Edit>,
        change: MutantChange,
    ) -> Self {
        let edit = edit.into();
        Self {
            operator,
            region,
            replacement: edit.render(source, region),
            edit,
            change,
            in_logger_call: false,
            skip: None,
            repeats: None,
        }
    }
}
