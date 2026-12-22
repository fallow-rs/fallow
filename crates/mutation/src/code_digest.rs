//! A digest of the code of a source text, without layout and plain comments.
//!
//! Two texts have the same digest when they have the same syntax tree nodes,
//! the same tokens and the same kept comments at the same token positions.
//! The tokens keep TypeScript types and the raw text of each string,
//! template, regular expression and JSX text. A kept comment is a comment
//! that a tool can read (see [`KEPT_COMMENT_MARKS`]).
//!
//! The syntax tree nodes are necessary: `return x` and `return` before a
//! line break and `x` have equal tokens but run different code.
//!
//! Code can still observe a difference between two texts with one digest: a
//! line position (for example in a stack trace) and the text of
//! `Function.prototype.toString`.

use oxc_ast::AstKind;
use sha2::{Digest, Sha256};

use crate::fingerprint::{Erase, Sink, Token, collect_with};
use crate::{SourceKind, parse_text};

/// The version of the digest rules. A change to the tokens, to the events or
/// to [`KEPT_COMMENT_MARKS`] needs a new version.
const VERSION: &[u8] = b"fallow-code-digest/1\0";

/// A comment that contains one of these texts stays in the digest, because a
/// transform, a bundler, a runner, a coverage tool or Fallow can read it.
const KEPT_COMMENT_MARKS: [&str; 26] = [
    // Transforms: the JSX runtime, call annotations, the Bun marker of a
    // transpiled file, macro markers, and the lint suppressions at which the
    // React Compiler skips a component.
    "@jsx",
    "#__",
    "@__",
    "@bun",
    "@ngInject",
    "i18n",
    "eslint-",
    "oxlint-",
    // Bundlers.
    "@vite-ignore",
    "webpack",
    "turbopack",
    // Runners.
    "@vitest-environment",
    "@jest-environment",
    // Coverage tools.
    "v8 ignore",
    "c8 ignore",
    "istanbul ignore",
    "node:coverage",
    // TypeScript.
    "@ts-expect-error",
    "@ts-ignore",
    "@ts-nocheck",
    "@ts-check",
    "<reference",
    "<amd-",
    // Source maps.
    "sourceMappingURL",
    "sourceURL",
    // Fallow.
    "fallow-",
];

fn is_kept_comment(text: &str) -> bool {
    KEPT_COMMENT_MARKS.iter().any(|mark| text.contains(mark))
}

#[derive(Default)]
struct DigestInput {
    events: Vec<u8>,
    tokens: Vec<u8>,
}

impl<'s> Sink<'s> for DigestInput {
    fn token(&mut self, _: usize, token: Token<'s>) {
        token.encode(|bytes| self.tokens.extend_from_slice(bytes));
    }

    fn event(&mut self, _: AstKind<'_>, code: u16) {
        self.events.extend_from_slice(&code.to_le_bytes());
    }
}

/// The digest of the code of `source`, or `None` when `source` does not parse
/// as `kind`. An edit of a plain comment or of the white space between two
/// tokens keeps the digest.
#[must_use]
pub fn code_digest(source: &str, kind: SourceKind) -> Option<[u8; 32]> {
    let allocator = oxc_allocator::Allocator::default();
    let parsed = parse_text(&allocator, source, kind);
    if parsed.fatal_error || parsed.diagnostics.has_errors() {
        return None;
    }
    let mut input = DigestInput::default();
    collect_with(&parsed.program, Erase::Trivia, is_kept_comment, &mut input);
    let mut hasher = Sha256::new();
    hasher.update(VERSION);
    hasher.update((input.events.len() as u64).to_le_bytes());
    hasher.update(&input.events);
    hasher.update(&input.tokens);
    Some(hasher.finalize().into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn same(left: &str, right: &str) -> bool {
        let digest = |source: &str| {
            code_digest(source, SourceKind::Tsx).unwrap_or_else(|| panic!("{source} parses"))
        };
        digest(left) == digest(right)
    }

    #[test]
    fn layout_and_plain_comments_keep_the_digest() {
        let plain = "export function f(a: number) { return a + 1; }\n";
        for edited in [
            "/* Copyright 2026 The Authors. */\nexport function f(a: number) { return a + 1; }\n",
            "export function f(\n  a: number,\n) {\n  return a + 1;\n}\n"
                .replace(",\n)", "\n)")
                .as_str(),
            "// adds one\nexport function f(a /* the value */: number) { return a + 1; } // done",
            "\r\nexport\tfunction f(a:number){return a+1;}",
        ] {
            assert!(same(plain, edited), "{edited}");
        }
    }

    #[test]
    fn an_edit_of_the_code_changes_the_digest() {
        for (what, left, right) in [
            (
                "a line break after return",
                "function f() { return x; }",
                "function f() { return\nx; }",
            ),
            (
                "the operand of an increment",
                "let c = a+ ++b;",
                "let c = a++ +b;",
            ),
            ("white space in a string", "f('a b');", "f('a  b');"),
            ("a comment-like string", "f('/* a */');", "f('/* b */');"),
            ("an escape in a string", r"f('\x41');", "f('A');"),
            (
                "white space in a template",
                "f(`a ${b} c`);",
                "f(`a ${b}  c`);",
            ),
            ("a comment-like template", "f(`// a`);", "f(`// b`);"),
            ("white space in a regex", "f(/a b/);", "f(/a  b/);"),
            (
                "white space in JSX text",
                "f(<p>a b</p>);",
                "f(<p>a  b</p>);",
            ),
            (
                "a comment-like JSX text",
                "f(<p>// a</p>);",
                "f(<p>// b</p>);",
            ),
            (
                "a JSX attribute",
                r#"f(<p id="a b" />);"#,
                r#"f(<p id="a  b" />);"#,
            ),
            ("a directive", "'use client';", "'use  client';"),
            (
                "an export name in quotes",
                "let a; export { a as 'x y' };",
                "let a; export { a as 'x  y' };",
            ),
            ("a type annotation", "let a: number;", "let a: string;"),
            ("a string type", "let a: 'x y';", "let a: 'x  y';"),
            ("a removed type", "let a: number;", "let a;"),
        ] {
            assert!(!same(left, right), "{what}");
        }
    }

    #[test]
    fn a_comment_that_a_tool_reads_stays_in_the_digest() {
        for (from, to) in [
            ("/* #__PURE__ */", "/* PURE */"),
            ("/* @__PURE__ */", "/* PURE */"),
            ("/* #__NO_SIDE_EFFECTS__ */", "/* none */"),
            ("/* #__INLINE__ */", "/* inline */"),
            (
                "/** @jsxImportSource preact */",
                "/** @jsxImportSource react */",
            ),
            ("/* @vite-ignore */", "/* ignore */"),
            (
                "/* webpackChunkName: \"a\" */",
                "/* webpackChunkName: \"b\" */",
            ),
            (
                "/* turbopackIgnore: true */",
                "/* turbopackIgnore: false */",
            ),
            ("/* v8 ignore next */", "/* v8 ignore start */"),
            ("/* c8 ignore next */", "/* next */"),
            ("/* istanbul ignore next */", "/* istanbul ignore if */"),
            ("/* node:coverage disable */", "/* node:coverage enable */"),
            ("/* @ts-expect-error */", "/* expected */"),
            ("/* @ts-ignore */", "/* ignored */"),
            ("/* @ts-nocheck */", "/* nocheck */"),
            ("/* @ts-check */", "/* check */"),
            (
                "/* @vitest-environment jsdom */",
                "/* @vitest-environment node */",
            ),
            (
                "/* @jest-environment jsdom */",
                "/* @jest-environment node */",
            ),
            ("/* eslint-disable react-hooks/rules-of-hooks */", "/* */"),
            ("/* fallow-ignore-next-line unused-export */", "/* */"),
        ] {
            let source = |comment: &str| format!("{comment} f(a, b);");
            assert!(!same(&source(from), &source(to)), "{from}");
        }
        assert!(!same(
            "/// <reference types=\"node\" />\nf();",
            "/// <reference types=\"bun\" />\nf();"
        ));
        assert!(!same(
            "f();\n//# sourceMappingURL=a.map",
            "f();\n//# sourceMappingURL=b.map"
        ));
        assert!(
            !same("/* @vite-ignore */ f(a);", "f(/* @vite-ignore */ a);"),
            "the token position of a kept comment"
        );
    }

    #[test]
    fn a_text_that_does_not_parse_has_no_digest() {
        assert_eq!(code_digest("export const a = ;", SourceKind::Ts), None);
        assert!(code_digest("export const a = 1;", SourceKind::Ts).is_some());
    }
}
