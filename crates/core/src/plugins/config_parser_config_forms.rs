//! The two forms of a config whose exports the parser rewrites.
//!
//! The rewritten form shows a config that a function or `Object.assign` gives.
//! The original form can show a value that a reader cannot follow in the
//! rewritten form, such as an argument that moves into a condition. So a plugin
//! reads both, and [`read_forms`] joins the results.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};

use oxc_allocator::CloneIn;
use oxc_ast::ast::Program;

use super::{ParsedConfigAst, const_inline, export_forms};

thread_local! {
    /// Whether the readers of this thread get the original form.
    static READS_ORIGINAL: Cell<bool> = const { Cell::new(false) };
    /// Whether a reader of this thread got a program with two forms.
    static HAS_TWO_FORMS: Cell<bool> = const { Cell::new(false) };
}

/// Read a config, and a second time in its original form when the parser
/// rewrote the exports of a file that `read` used. `join` adds the values of the
/// second result to the first one.
pub fn read_forms<R>(mut read: impl FnMut() -> R, join: impl FnOnce(&mut R, R)) -> R {
    let outer = HAS_TWO_FORMS.replace(false);
    let mut result = read();
    if HAS_TWO_FORMS.get() && !READS_ORIGINAL.get() {
        const_inline::clear_program_caches();
        READS_ORIGINAL.set(true);
        let original = read();
        READS_ORIGINAL.set(false);
        const_inline::clear_program_caches();
        join(&mut result, original);
    }
    HAS_TWO_FORMS.set(outer);
    result
}

/// Carries the selected form to a worker thread, and the use of a program with
/// two forms back.
pub(super) struct CarriedForm {
    reads_original: bool,
    has_two_forms: AtomicBool,
}

impl CarriedForm {
    pub(super) fn current() -> Self {
        Self {
            reads_original: READS_ORIGINAL.get(),
            has_two_forms: AtomicBool::new(false),
        }
    }

    pub(super) fn run<R>(&self, read: impl FnOnce() -> R) -> R {
        let outer = (
            READS_ORIGINAL.replace(self.reads_original),
            HAS_TWO_FORMS.replace(false),
        );
        let result = read();
        if HAS_TWO_FORMS.get() {
            self.has_two_forms.store(true, Ordering::Relaxed);
        }
        READS_ORIGINAL.set(outer.0);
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
        Some(if READS_ORIGINAL.get() {
            original
        } else {
            program
        })
    }

    pub(super) fn program(&self) -> Option<&Program<'a>> {
        let allocator = self.allocator?;
        let literal = self.literal.get_or_init(|| self.parse(allocator));
        if self.json {
            return Some(literal);
        }
        let (expanded, is_changed) = self
            .expanded
            .get_or_init(|| export_forms::expand(allocator, literal, self.source.len()));
        let original = self.original.get();
        if !is_changed && original.is_none() {
            return Some(expanded);
        }
        HAS_TWO_FORMS.set(true);
        if !READS_ORIGINAL.get() {
            return Some(expanded);
        }
        Some(self.expanded_original.get_or_init(|| {
            let mut program = original.unwrap_or(literal).clone_in(allocator);
            const_inline::inline_program(allocator, &mut program, self.source.len());
            program
        }))
    }
}
