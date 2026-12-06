//! Records the static callee paths that `banned-call`, `banned-effect` and
//! `boundaries.calls.forbidden` match.

use fallow_types::extract::CalleeUse;
use oxc_ast::ast::Expression;

use super::ModuleInfoExtractor;
use super::visit_impl::flatten_callee_path;

const STACK_PATH_CAP: usize = 128;

impl ModuleInfoExtractor {
    /// Record the statically flattenable callee path of a call or `new` site. Each site is
    /// kept, grouped under one entry per path and form, so a suppression comment covers one
    /// site only. Capture is unconditional because extraction is config-blind. Computed
    /// members, dynamic dispatch, and optional-chaining callees flatten to `None` and stay
    /// uncaptured (documented false negatives).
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

        let Some(callee_path) = flatten_callee_path(callee) else {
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
