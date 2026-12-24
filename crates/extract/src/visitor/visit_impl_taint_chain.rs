//! Chained taint identifier collection.

use oxc_ast::ast::*;

use super::NEXT_PARAMS_SOURCE;
use super::visit_source_paths::value_operands::{
    member_read_root, reads_new_value, unwrap_value, value_operands,
};
use super::visit_source_paths::{is_env_path, request_read_prefix};

/// How an initializer reads a tainted local. A later kind chains fewer sources.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum ChainRead {
    /// The value, or a text that embeds it.
    Value,
    /// A form that selects or converts the value (`a || "x"`). An environment
    /// value does not chain through it: `port || 3000` is a setting.
    Selected,
    /// A property of the value (`body.url`). Only request data chains through it.
    Member,
}

impl ChainRead {
    fn admits(self, source_path: &str) -> bool {
        match self {
            Self::Value => true,
            Self::Selected => !is_env_path(source_path),
            Self::Member => {
                source_path == NEXT_PARAMS_SOURCE || request_read_prefix(source_path).is_some()
            }
        }
    }
}

/// A local that a declarator reads for its value.
pub(super) struct ChainedIdent {
    name: String,
    read: ChainRead,
}

impl ChainedIdent {
    /// The local itself, as in `const { id } = a`.
    pub(super) fn whole(name: &str) -> Self {
        Self {
            name: name.to_string(),
            read: ChainRead::Value,
        }
    }

    pub(super) fn name(&self) -> &str {
        &self.name
    }

    /// Whether a binding of this local with this source chains.
    pub(super) fn chains(&self, local: &str, source_path: &str) -> bool {
        self.name == local && self.read.admits(source_path)
    }
}

/// Collect the locals that give an initializer its value, for the taint chain
/// of issue #1146. `value_operands` decides which parts count.
///
/// An unknown call stays out, because a sanitizer can be there. A test that can
/// be a check stays out too.
pub(super) fn collect_chained_taint_idents(expr: &Expression<'_>, out: &mut Vec<ChainedIdent>) {
    collect_chained(expr, ChainRead::Value, Place::Value, out);
}

/// Where the walk is, relative to a member read without a local at its root.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    /// Not below such a read, or below a conversion in it: `a` in
    /// `JSON.parse(a).url`.
    Value,
    /// The object of the read. A new search for the root at each link of
    /// `f()[0][0]` is quadratic.
    Object,
    /// An operand of a choice that is the object: `a` in `(a || {}).url`.
    Choice,
}

impl Place {
    /// The place of the operands of `expr`, which is itself at `self`.
    fn below(self, expr: &Expression<'_>) -> Self {
        match expr {
            Expression::StaticMemberExpression(member) if reads_new_value(member) => Self::Value,
            Expression::StaticMemberExpression(_) | Expression::ComputedMemberExpression(_) => {
                Self::Object
            }
            Expression::LogicalExpression(_)
            | Expression::ConditionalExpression(_)
            | Expression::SequenceExpression(_)
                if self != Self::Value =>
            {
                Self::Choice
            }
            _ => Self::Value,
        }
    }
}

fn collect_chained(
    expr: &Expression<'_>,
    read: ChainRead,
    place: Place,
    out: &mut Vec<ChainedIdent>,
) {
    let expr = unwrap_value(expr);
    if let Expression::Identifier(ident) = expr {
        let read = if place == Place::Value {
            read
        } else {
            ChainRead::Member
        };
        push_chained(ident.name.as_str(), read, out);
        return;
    }
    if place != Place::Object
        && let Some(root) = member_read_root(expr)
    {
        push_chained(root, ChainRead::Member, out);
        return;
    }
    // A member read of another form, such as `JSON.parse(raw).url`, too.
    let value = value_operands(expr);
    let read = if value.selects {
        read.max(ChainRead::Selected)
    } else {
        read
    };
    let below = place.below(expr);
    for operand in value.operands {
        collect_chained(operand, read, below, out);
    }
}

/// Keep each local one time, with the read that chains most sources.
fn push_chained(name: &str, read: ChainRead, out: &mut Vec<ChainedIdent>) {
    match out.iter_mut().find(|known| known.name == name) {
        Some(known) => known.read = known.read.min(read),
        None => out.push(ChainedIdent {
            name: name.to_string(),
            read,
        }),
    }
}
