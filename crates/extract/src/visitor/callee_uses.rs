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
                self.note_callee_root(span_start, ident.span.start);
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
                            self.note_callee_root(span_start, object.span.start);
                            self.push_callee_use_str(path, span_start, is_new);
                            return;
                        }
                    }
                }
            }
            _ => {}
        }

        let Some((callee_path, root_start)) = flatten_callee_use_path(callee) else {
            return;
        };
        if let Some(root_start) = root_start {
            self.note_callee_root(span_start, root_start);
        }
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
            root_local: false,
        });
    }

    /// Keep the start of the root identifier of a site when it is not the
    /// start of the site: a `new` expression, a parenthesized callee or a
    /// type assertion. Most sites start with their root, so the list stays
    /// short.
    fn note_callee_root(&mut self, site_start: u32, root_start: u32) {
        if site_start != root_start {
            self.callee_root_starts.push((site_start, root_start));
        }
    }

    /// The callee uses that the semantic pass checks for a local root.
    pub fn callee_uses(&self) -> &[CalleeUse] {
        &self.callee_uses
    }

    /// The root identifier start of each site that does not start with its
    /// root, as `(site start, root start)` pairs.
    pub fn callee_root_starts(&self) -> &[(u32, u32)] {
        &self.callee_root_starts
    }

    /// Move each site in `local` to an entry with `root_local` set, one entry
    /// per path and form. A site whose root hides an import then does not
    /// take the import in the callee rules.
    pub fn split_local_callee_uses(&mut self, local: &rustc_hash::FxHashSet<u32>) {
        if local.is_empty() {
            return;
        }
        let mut moved = Vec::new();
        for callee in &mut self.callee_uses {
            let (local_sites, other_sites): (Vec<u32>, Vec<u32>) = callee
                .span_starts
                .iter()
                .partition(|start| local.contains(start));
            if local_sites.is_empty() {
                continue;
            }
            callee.span_starts = other_sites;
            moved.push(CalleeUse {
                callee_path: callee.callee_path.clone(),
                span_starts: local_sites,
                is_new: callee.is_new,
                root_local: true,
            });
        }
        // An entry keeps at least one site. The retain moves the entries, so
        // the path indices no longer apply, and a later site starts a new
        // entry.
        self.callee_uses
            .retain(|callee| !callee.span_starts.is_empty());
        self.callee_uses.append(&mut moved);
        self.callee_call_index.clear();
        self.callee_new_index.clear();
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
            root_local: false,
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
///
/// The second value is the start of the root identifier, `None` for `this`.
fn flatten_callee_use_path(mut expr: &Expression<'_>) -> Option<(String, Option<u32>)> {
    let mut properties = Vec::new();
    let (root, root_start) = loop {
        crate::cost::walk_step();
        match expr {
            Expression::Identifier(ident) => break (ident.name.as_str(), Some(ident.span.start)),
            Expression::ThisExpression(_) if properties.len() >= 2 => break ("this", None),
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
    Some((join_member_path(root, &properties), root_start))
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
