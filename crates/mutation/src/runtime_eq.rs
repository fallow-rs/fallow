//! Structural and token comparison of two versions of a file after erasing
//! TypeScript type-only syntax and comments.
//!
//! Two texts compare equal only when they have the same runtime AST skeleton
//! and the same non-erased runtime tokens. Non-erasable TypeScript syntax
//! (non-ambient enums, non-ambient namespaces, constructor parameter
//! properties, `export =`, and value `import =`) stays in both outputs, so any
//! edit to runtime code compares unequal.

use crate::fingerprint::RuntimeFingerprint;
use crate::{SourceKind, parse_text};

/// Outcome of comparing two versions of a file after erasing comments and
/// erasable TypeScript syntax.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RuntimeComparison {
    /// True when both versions have the same external-module status, runtime
    /// AST skeleton, and runtime tokens.
    pub same_runtime: bool,
    /// True when `patched` introduces a runtime module specifier (`import`,
    /// `export ... from`, `import = require(...)`, or dynamic `import()` /
    /// `require()`) that was not present in `original`, so the original static
    /// import graph may not cover the patched file's dependencies.
    pub adds_module_specifier: bool,
}

/// Compares `original` and `patched` as `kind` after erasing non-pragma
/// comments and erasable TypeScript syntax.
#[must_use]
pub fn compare_runtime(original: &str, patched: &str, kind: SourceKind) -> RuntimeComparison {
    let alloc_a = oxc_allocator::Allocator::default();
    let parsed_a = parse_text(&alloc_a, original, kind);
    if parsed_a.fatal_error || parsed_a.diagnostics.has_errors() {
        return RuntimeComparison {
            same_runtime: false,
            adds_module_specifier: true,
        };
    }
    let alloc_b = oxc_allocator::Allocator::default();
    let parsed_b = parse_text(&alloc_b, patched, kind);
    if parsed_b.fatal_error || parsed_b.diagnostics.has_errors() {
        return RuntimeComparison {
            same_runtime: false,
            adds_module_specifier: true,
        };
    }
    let original = RuntimeFingerprint::new(&parsed_a.program);
    let patched = RuntimeFingerprint::new(&parsed_b.program);
    RuntimeComparison {
        same_runtime: original.same_runtime(&patched),
        adds_module_specifier: patched.adds_module_specifier_to(&original),
    }
}

/// True when `original` and `patched` both parse as `kind` and have the same
/// external-module status, runtime AST skeleton, and runtime tokens after
/// erasing non-pragma comments and erasable TypeScript syntax.
///
/// Source reflection such as `Function.prototype.toString()` over comments or
/// whitespace is outside this guarantee.
///
/// Returns `false` when either text fails to parse or when any runtime token,
/// JSX pragma comment, decorator metadata input, ambient `const enum`,
/// module-loading import/export, external-module status, or runtime AST node
/// differs.
#[must_use]
pub fn same_runtime(original: &str, patched: &str, kind: SourceKind) -> bool {
    compare_runtime(original, patched, kind).same_runtime
}
