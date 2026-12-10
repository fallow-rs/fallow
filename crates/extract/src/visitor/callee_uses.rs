//! Records the static callee paths that `banned-call`, `banned-effect` and
//! `boundaries.calls.forbidden` match.

use fallow_types::extract::CalleeUse;
use oxc_ast::ast::{ChainElement, Expression};

use super::ModuleInfoExtractor;
use super::visit_impl::join_member_path;

const STACK_PATH_CAP: usize = 128;

impl ModuleInfoExtractor {
    /// Record the statically flattenable callee path of a call or `new` site. Each site is
    /// kept, grouped under one entry per path and form, so a suppression comment covers one
    /// site only. Capture is unconditional because extraction is config-blind. Non-identifier
    /// computed members and dynamic dispatch flatten to `None` and stay uncaptured (documented
    /// false negatives). See [`flatten_callee_use_path`] for the accepted forms.
    pub(super) fn record_callee_use(
        &mut self,
        callee: &Expression<'_>,
        span_start: u32,
        is_new: bool,
    ) {
        match callee {
            Expression::Identifier(ident) => {
                crate::cost::walk_step();
                self.push_callee_use_str(ident.name.as_str(), span_start, is_new);
                return;
            }
            Expression::StaticMemberExpression(member) => {
                if let Expression::Identifier(object) = &member.object {
                    let obj = object.name.as_str();
                    let prop = member.property.name.as_str();
                    let len = obj.len() + 1 + prop.len();
                    if len <= STACK_PATH_CAP {
                        let mut buf = [0u8; STACK_PATH_CAP];
                        buf[..obj.len()].copy_from_slice(obj.as_bytes());
                        buf[obj.len()] = b'.';
                        buf[obj.len() + 1..len].copy_from_slice(prop.as_bytes());
                        if let Ok(path) = std::str::from_utf8(&buf[..len]) {
                            crate::cost::walk_step();
                            crate::cost::walk_step();
                            self.push_callee_use_str(path, span_start, is_new);
                            return;
                        }
                    }
                }
            }
            _ => {}
        }

        let Some(callee_path) = flatten_callee_use_path(callee) else {
            return;
        };
        let index = if is_new {
            &mut self.callee_new_index
        } else {
            &mut self.callee_call_index
        };
        if let Some(&pos) = index.get(callee_path.as_str()) {
            self.callee_uses[pos].span_starts.push(span_start);
            return;
        }
        let pos = self.callee_uses.len();
        index.insert(callee_path.clone(), pos);
        self.callee_uses.push(CalleeUse {
            callee_path,
            span_starts: vec![span_start],
            is_new,
        });
    }

    fn push_callee_use_str(&mut self, callee_path: &str, span_start: u32, is_new: bool) {
        let index = if is_new {
            &mut self.callee_new_index
        } else {
            &mut self.callee_call_index
        };
        if let Some(&pos) = index.get(callee_path) {
            self.callee_uses[pos].span_starts.push(span_start);
            return;
        }
        let pos = self.callee_uses.len();
        let owned = callee_path.to_owned();
        index.insert(owned.clone(), pos);
        self.callee_uses.push(CalleeUse {
            callee_path: owned,
            span_starts: vec![span_start],
            is_new,
        });
    }
}

/// Flatten a callee to the dotted path that callee patterns match.
///
/// - The root is an identifier (`db.booking.update`) or `this`.
/// - A chain on a field of `this` (`this.db.booking.update`) is accepted, so a
///   `*.booking.update` pattern reaches a client that a class stores on `this`.
/// - A direct member of `this` (`this.update`) returns `None`: it calls a method of the
///   class itself, so a `*.update` pattern for an injected receiver must not match it.
///   The security catalogue makes the same split (`is_this_member_path`).
/// - Static string-literal computed members (`performance['now']`) flatten when the
///   literal is a valid JavaScript identifier name. Non-identifier keys such as
///   `obj['a.b']` and non-literal keys return `None`.
/// - Parentheses and TypeScript wrappers (`x!`, `x as T`, `x satisfies T`, `<T>x`) do not
///   change the runtime callee, so the walk looks through them.
fn flatten_callee_use_path(mut expr: &Expression<'_>) -> Option<String> {
    let mut properties = Vec::new();
    let root = loop {
        crate::cost::walk_step();
        match expr {
            Expression::Identifier(ident) => break ident.name.as_str(),
            Expression::ThisExpression(_) if properties.len() >= 2 => break "this",
            Expression::StaticMemberExpression(member) => {
                properties.push(member.property.name.as_str());
                expr = &member.object;
            }
            Expression::ComputedMemberExpression(member) => {
                let key = static_callee_property_key(&member.expression)?;
                properties.push(key);
                expr = &member.object;
            }
            Expression::ChainExpression(chain) => match &chain.expression {
                ChainElement::StaticMemberExpression(member) => {
                    properties.push(member.property.name.as_str());
                    expr = &member.object;
                }
                ChainElement::ComputedMemberExpression(member) => {
                    let key = static_callee_property_key(&member.expression)?;
                    properties.push(key);
                    expr = &member.object;
                }
                ChainElement::TSNonNullExpression(inner) => expr = &inner.expression,
                ChainElement::CallExpression(_) | ChainElement::PrivateFieldExpression(_) => {
                    return None;
                }
            },
            Expression::ParenthesizedExpression(inner) => expr = &inner.expression,
            Expression::TSNonNullExpression(inner) => expr = &inner.expression,
            Expression::TSAsExpression(inner) => expr = &inner.expression,
            Expression::TSSatisfiesExpression(inner) => expr = &inner.expression,
            Expression::TSTypeAssertion(inner) => expr = &inner.expression,
            _ => return None,
        }
    };
    Some(join_member_path(root, &properties))
}

/// Extract a valid JavaScript identifier name from a static string-literal
/// computed property key, unwrapping parentheses and TypeScript wrappers.
fn static_callee_property_key<'a>(mut expr: &'a Expression<'a>) -> Option<&'a str> {
    loop {
        crate::cost::walk_step();
        match expr {
            Expression::ParenthesizedExpression(inner) => expr = &inner.expression,
            Expression::TSNonNullExpression(inner) => expr = &inner.expression,
            Expression::TSAsExpression(inner) => expr = &inner.expression,
            Expression::TSSatisfiesExpression(inner) => expr = &inner.expression,
            Expression::TSTypeAssertion(inner) => expr = &inner.expression,
            Expression::StringLiteral(lit) => {
                let key = lit.value.as_str()?;
                return oxc_syntax::identifier::is_identifier_name(key).then_some(key);
            }
            _ => return None,
        }
    }
}
