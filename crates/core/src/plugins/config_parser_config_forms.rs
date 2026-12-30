//! The two forms of a config whose exports the parser rewrites.
//!
//! The rewritten form shows a config that a function or `Object.assign` gives.
//! The original form can show a value that a reader cannot follow in the
//! rewritten form, such as an argument that moves into a condition. So a plugin
//! reads both, and [`read_forms`] joins the results. A reader that does not use
//! [`read_forms`] gets the original form only, because it cannot join.

use std::cell::Cell;
use std::hash::Hash;
use std::sync::atomic::{AtomicBool, Ordering};

use oxc_allocator::CloneIn;
use oxc_ast::ast::Program;
use rustc_hash::FxHashSet;

use super::{ParsedConfigAst, const_inline, export_forms};

/// The form that the readers of a thread get.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Form {
    /// The original form, outside [`read_forms`].
    Single,
    /// The first read of [`read_forms`].
    Rewritten,
    /// The second read of [`read_forms`].
    Original,
}

thread_local! {
    static FORM: Cell<Form> = const { Cell::new(Form::Single) };
    /// Whether a reader of this thread got a program with two forms.
    static HAS_TWO_FORMS: Cell<bool> = const { Cell::new(false) };
}

/// Read a config, and a second time in its original form when the parser
/// rewrote the exports of a file that `read` used. `join` adds the values of the
/// second result to the first one. A call inside `read` keeps the form of the
/// outer call, so one result never has values of different forms.
pub fn read_forms<R>(mut read: impl FnMut() -> R, join: impl FnOnce(&mut R, R)) -> R {
    if FORM.get() != Form::Single {
        return read();
    }
    let outer_has_two = HAS_TWO_FORMS.replace(false);
    const_inline::clear_program_caches();
    FORM.set(Form::Rewritten);
    let mut result = read();
    const_inline::clear_program_caches();
    let has_two = HAS_TWO_FORMS.get();
    if has_two {
        FORM.set(Form::Original);
        let original = read();
        const_inline::clear_program_caches();
        join(&mut result, original);
    }
    FORM.set(Form::Single);
    HAS_TWO_FORMS.set(outer_has_two || has_two);
    result
}

/// The value that the original form gives, or else the one of the rewritten
/// form, also in the second read of [`read_forms`].
pub fn read_either<R>(mut read: impl FnMut() -> Option<R>) -> Option<R> {
    let found = read();
    if found.is_some() || FORM.get() != Form::Original {
        return found;
    }
    const_inline::clear_program_caches();
    FORM.set(Form::Rewritten);
    let found = read();
    FORM.set(Form::Original);
    const_inline::clear_program_caches();
    found
}

/// Put the values of `original` before the other values of `result`.
pub fn join_lists<T: Eq + Hash>(result: &mut Option<Vec<T>>, original: Option<Vec<T>>) {
    let Some(mut values) = original else {
        return;
    };
    let mut added = result.take().unwrap_or_default();
    let known: FxHashSet<&T> = values.iter().collect();
    added.retain(|value| !known.contains(value));
    values.append(&mut added);
    *result = Some(values);
}

/// Carries the selected form to a worker thread, and the use of a program with
/// two forms back.
pub(super) struct CarriedForm {
    form: Form,
    has_two_forms: AtomicBool,
}

impl CarriedForm {
    pub(super) fn current() -> Self {
        Self {
            form: FORM.get(),
            has_two_forms: AtomicBool::new(false),
        }
    }

    pub(super) fn run<R>(&self, read: impl FnOnce() -> R) -> R {
        let outer = (FORM.replace(self.form), HAS_TWO_FORMS.replace(false));
        let result = read();
        if HAS_TWO_FORMS.get() {
            self.has_two_forms.store(true, Ordering::Relaxed);
        }
        FORM.set(outer.0);
        HAS_TWO_FORMS.set(outer.1);
        result
    }

    /// Tell the thread of the caller that a program had two forms.
    pub(super) fn finish<R>(&self, result: R) -> R {
        if self.has_two_forms.load(Ordering::Relaxed) {
            HAS_TWO_FORMS.set(true);
        }
        result
    }
}

impl<'a> ParsedConfigAst<'_, 'a> {
    /// The syntax for plugins that accept only literal values.
    pub(crate) fn literal(&self) -> Option<&Program<'a>> {
        let allocator = self.allocator?;
        let program = self.literal.get_or_init(|| self.parse(allocator));
        let Some(original) = self.original.get() else {
            return Some(program);
        };
        HAS_TWO_FORMS.set(true);
        Some(if FORM.get() == Form::Rewritten {
            program
        } else {
            original
        })
    }

    /// Whether the readers get a rewritten config that [`Self::literal`] does not
    /// show.
    pub(crate) fn literal_misses_rewrite(&self) -> bool {
        FORM.get() == Form::Rewritten
            && self
                .expanded
                .get()
                .is_some_and(|(_, is_changed)| *is_changed)
    }

    pub(super) fn program(&self) -> Option<&Program<'a>> {
        let allocator = self.allocator?;
        let literal = self.literal.get_or_init(|| self.parse(allocator));
        if self.json {
            return Some(literal);
        }
        let original = self.original.get();
        let expanded = if FORM.get() == Form::Rewritten {
            Some(
                self.expanded
                    .get_or_init(|| export_forms::expand(allocator, literal, self.source.len())),
            )
        } else {
            self.expanded.get()
        };
        if let Some((expanded, is_changed)) = expanded {
            let has_two = *is_changed || original.is_some();
            if has_two {
                HAS_TWO_FORMS.set(true);
            }
            if !has_two || FORM.get() == Form::Rewritten {
                return Some(expanded);
            }
        }
        Some(self.expanded_original.get_or_init(|| {
            let mut program = original.unwrap_or(literal).clone_in(allocator);
            const_inline::inline_program(allocator, &mut program, self.source.len());
            program
        }))
    }
}
