//! Dotted source paths of member chains for the taint-source bindings.

use oxc_ast::ast::*;

use rustc_hash::FxHashSet;

use super::{ReadShape, SourceReads, is_found_source_path, member_name, read_shape};

/// The most links a recorded receiver name holds (`a` plus 64 `.b`).
///
/// No real receiver path is this deep, and factory credit reads only the start
/// of a path. Without a cap, each link of a long chain records the full name of
/// its receiver, so the output grows with the square of the chain length. The
/// builders return `None` past the cap, so every caller treats a deeper
/// receiver as a name it cannot read: it records no member access and no
/// binding key for it.
pub const MAX_RECORDED_CHAIN_LINKS: usize = 64;

/// Flatten an expression to a dotted member path, unwrapping `await`, parens,
/// type assertions and optional chains. Returns `None` for anything that is not
/// an identifier-rooted chain of static property names (call results, dynamic
/// keys, etc. are not flattened: a conservative miss, never a wrong source
/// link). A key with a dot gives no path, because it reads as two properties.
///
/// The security-sink walk asks for this path at every link of a chain, so a
/// path longer than `MAX_RECORDED_CHAIN_LINKS` links is `None`. One call then
/// stays bounded, and the walk is linear in the chain length.
pub(super) fn flatten_member_path(expr: &Expression<'_>) -> Option<String> {
    let mut properties = Vec::new();
    let mut expr = expr;
    let root = loop {
        crate::cost::walk_step();
        if properties.len() > MAX_RECORDED_CHAIN_LINKS {
            return None;
        }
        let value = match read_shape(expr) {
            ReadShape::Member(member) => {
                let property = member_name(member)?;
                if property.contains('.') {
                    return None;
                }
                properties.push(property);
                expr = member.object();
                continue;
            }
            ReadShape::Call(_) => return None,
            ReadShape::Other(value) => value,
        };
        match value {
            Expression::AwaitExpression(await_expr) => expr = &await_expr.argument,
            Expression::Identifier(ident) => break ident.name.as_str(),
            // `import.meta` is a meta property, not a member chain; flattening it as
            // `import.meta` lets `import.meta.env.X` reads be modeled as a source the
            // same way `process.env.X` is (issue #890, Vite secrets).
            Expression::ImportMeta(_) => break "import.meta",
            Expression::NewTarget(_) => break "new.target",
            _ => return None,
        }
    };
    let path = join_member_path(root, &properties);
    (!is_found_source_path(&path)).then_some(path)
}

/// `root.p1.p2...` from the properties of a member chain, outermost first.
pub(in crate::visitor) fn join_member_path(
    root: &str,
    properties_outermost_first: &[impl AsRef<str>],
) -> String {
    let len = root.len()
        + properties_outermost_first
            .iter()
            .map(|property| property.as_ref().len() + 1)
            .sum::<usize>();
    let mut path = String::with_capacity(len);
    path.push_str(root);
    for property in properties_outermost_first.iter().rev() {
        path.push('.');
        path.push_str(property.as_ref());
    }
    path
}

/// The source path for a DIRECT binding (`const id = req.query.id`): the OBJECT
/// path of the member-access init, i.e. the chain with its final property
/// dropped (`req.query`), also when that property is a dynamic key
/// (`req.query[name]`). A bare-identifier init (`const x = req`) has no object
/// to drop and is not a source binding on its own (`None`). A PUBLIC env var
/// (`process.env.NEXT_PUBLIC_X`, `import.meta.env.VITE_Y`) is build-inlined and
/// is NOT a secret source, so it is dropped here (issue #890).
fn tainted_source_path(expr: &Expression<'_>) -> Option<String> {
    match read_shape(expr) {
        ReadShape::Other(Expression::AwaitExpression(await_expr)) => {
            tainted_source_path(&await_expr.argument)
        }
        ReadShape::Member(member) => {
            if let Some(full) = flatten_member_path(expr)
                && fallow_types::extract::is_public_env_path(&full)
            {
                return None;
            }
            flatten_member_path(member.object())
        }
        _ => None,
    }
}

pub(super) fn push_unique_string(out: &mut Vec<String>, value: String) {
    if !out.iter().any(|existing| {
        crate::cost::walk_step();
        existing == &value
    }) {
        out.push(value);
    }
}

#[cfg(test)]
thread_local! {
    /// Candidate scans on this thread, so a test can pin a linear walk.
    static CANDIDATE_SCANS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub(super) fn source_path_candidates(expr: &Expression<'_>) -> Vec<String> {
    #[cfg(test)]
    CANDIDATE_SCANS.with(|scans| scans.set(scans.get() + 1));
    let mut out = Vec::new();
    if let Some(path) = flatten_member_path(expr) {
        push_unique_string(&mut out, path);
    }
    if let Some(path) = tainted_source_path(expr) {
        push_unique_string(&mut out, path);
    }
    out
}

pub(super) fn binding_source_path_candidates(
    expr: &Expression<'_>,
    reads: &SourceReads,
) -> Vec<String> {
    let mut out = UniqueNames::default();
    collect_binding_source_path_candidates(expr, reads, &mut out);
    out.into_vec()
}

/// Distinct names and paths in first-seen order. An array of N distinct reads
/// gives N names, and a scan of the list at each push is quadratic.
#[derive(Default)]
pub(super) struct UniqueNames {
    names: Vec<String>,
    seen: FxHashSet<String>,
}

impl UniqueNames {
    pub(super) fn push(&mut self, name: &str) {
        if !self.seen.contains(name) {
            self.seen.insert(name.to_owned());
            self.names.push(name.to_owned());
        }
    }

    pub(super) fn into_vec(self) -> Vec<String> {
        self.names
    }
}

fn collect_binding_source_path_candidates(
    expr: &Expression<'_>,
    reads: &SourceReads,
    out: &mut UniqueNames,
) {
    // Unwrap the wrappers first. Their own candidates are those of the inner
    // expression (parens, `await`) or none (TS wrappers), and a candidate scan at
    // each layer of `await await ... x` is quadratic.
    let mut expr = expr;
    loop {
        crate::cost::walk_step();
        expr = expr.get_inner_expression();
        let Expression::AwaitExpression(await_expr) = expr else {
            break;
        };
        expr = &await_expr.argument;
    }
    if let Some(source) = reads.of_chain(expr) {
        out.push(source);
        return;
    }
    let mut paths = source_path_candidates(expr);
    reads.remove_other_names(expr, &mut paths);
    for path in paths {
        out.push(&path);
    }

    match expr {
        Expression::TemplateLiteral(template) => {
            for expression in &template.expressions {
                collect_binding_source_path_candidates(expression, reads, out);
            }
        }
        Expression::BinaryExpression(binary)
            if binary.operator == oxc_ast::ast::BinaryOperator::Addition =>
        {
            collect_binding_source_path_candidates(&binary.left, reads, out);
            collect_binding_source_path_candidates(&binary.right, reads, out);
        }
        Expression::ObjectExpression(object) => {
            for property in &object.properties {
                let ObjectPropertyKind::ObjectProperty(property) = property else {
                    continue;
                };
                collect_binding_source_path_candidates(&property.value, reads, out);
            }
        }
        _ => {}
    }
}

#[cfg(all(test, not(miri)))]
mod tests {
    use super::*;

    /// Run `check` on the expression of the module statement `source`.
    fn with_expression<R>(source: &str, check: impl FnOnce(&Expression<'_>) -> R) -> R {
        let allocator = oxc_allocator::Allocator::default();
        let parsed =
            oxc_parser::Parser::new(&allocator, source, oxc_span::SourceType::mjs()).parse();
        assert!(parsed.diagnostics.is_empty(), "the fixture must parse");
        let Some(Statement::ExpressionStatement(statement)) = parsed.program.body.first() else {
            panic!("expected an expression statement");
        };
        check(&statement.expression)
    }

    #[test]
    fn flatten_member_path_builds_a_chain_at_the_cap() {
        let links = ".b".repeat(MAX_RECORDED_CHAIN_LINKS);
        let path = with_expression(&format!("a{links};"), flatten_member_path);
        assert_eq!(path, Some(format!("a{links}")));
    }

    #[test]
    fn flatten_member_path_refuses_a_chain_past_the_cap() {
        let links = ".b".repeat(MAX_RECORDED_CHAIN_LINKS + 1);
        assert_eq!(
            with_expression(&format!("a{links};"), flatten_member_path),
            None
        );
    }

    #[test]
    fn concat_operands_give_distinct_candidates_in_first_seen_order() {
        let candidates = with_expression(
            "req.query + `${req.body}` + req.query + req.body;",
            |expr| binding_source_path_candidates(expr, &SourceReads::default()),
        );
        assert_eq!(candidates, ["req.query", "req", "req.body"]);
    }

    #[test]
    fn awaits_around_a_source_give_its_candidates_in_one_scan() {
        let plain = with_expression("req.query;", |expr| {
            binding_source_path_candidates(expr, &SourceReads::default())
        });
        CANDIDATE_SCANS.with(|scans| scans.set(0));
        let awaited = with_expression(&format!("{}(req.query);", "await ".repeat(200)), |expr| {
            binding_source_path_candidates(expr, &SourceReads::default())
        });
        assert_eq!(awaited, plain);
        assert_eq!(plain, ["req.query", "req"]);
        // A scan at each `await` layer is quadratic on a long chain.
        assert_eq!(CANDIDATE_SCANS.with(std::cell::Cell::get), 1);
    }
}
