//! Health complexity of the inline `<script>` blocks in an Astro template.
//!
//! Astro bundles a plain `<script>` and ships an `is:inline` or `define:vars`
//! script unchanged. Both kinds are client code that the project owns, so the
//! functions in each block get the same scores as the functions of a Vue or
//! Svelte `<script>` block. A block that loads an external file (`src`) or that
//! holds data instead of code (`type="application/ld+json"`) has no score.

use std::sync::LazyLock;

use oxc_span::SourceType;

use fallow_types::extract::FunctionComplexity;

use super::SRC_ATTR_RE;
use crate::sfc::SfcScript;

/// Regex capturing the value of a `type` attribute on a script tag.
static TYPE_ATTR_RE: LazyLock<regex::Regex> = LazyLock::new(|| {
    crate::static_regex(
        r#"(?i)(?:^|\s)type\s*=\s*(?:"(?P<dq>[^"]*)"|'(?P<sq>[^']*)'|(?P<bare>[^\s"'>]+))"#,
    )
});

/// `type` attribute values that mark a script body as JavaScript. The browser
/// runs the classic and module types. Partytown runs `text/partytown` scripts
/// in a web worker, so they are JavaScript too.
const JS_SCRIPT_TYPES: &[&str] = &[
    "",
    "module",
    "text/javascript",
    "application/javascript",
    "text/ecmascript",
    "application/ecmascript",
    "text/partytown",
];

pub(super) struct ScriptComplexity<'a> {
    pub line_offsets: &'a [u32],
    pub functions: &'a mut Vec<FunctionComplexity>,
}

impl ScriptComplexity<'_> {
    /// Astro skips import extraction for scripts with attributes. Only the
    /// complexity pass needs their syntax, so a nesting refusal skips just the score.
    pub fn score_unprocessed(&mut self, attrs: &str, body: &str, offset: usize) {
        if holds_inline_code(attrs) {
            crate::nesting::parse_bounded_or_default(body, SourceType::ts(), |parsed| {
                self.score(&parsed.program, offset);
            });
        }
    }

    pub fn score(&mut self, program: &oxc_ast::ast::Program<'_>, offset: usize) {
        let script = SfcScript {
            body: program.source_text.to_owned(),
            is_typescript: true,
            is_jsx: false,
            byte_offset: offset,
            src: None,
            src_span: None,
            is_setup: false,
            is_context_module: false,
            generic_attr: None,
        };
        self.functions
            .extend(crate::sfc::translate_script_complexity(
                &script,
                program,
                self.line_offsets,
            ));
    }
}

/// Return `true` when a script tag with these attributes runs its own body as
/// JavaScript: it has no `src` attribute and its `type` is a JavaScript type.
fn holds_inline_code(attrs: &str) -> bool {
    if SRC_ATTR_RE.is_match(attrs) {
        return false;
    }
    let Some(cap) = TYPE_ATTR_RE.captures(attrs) else {
        return true;
    };
    let value = cap
        .name("dq")
        .or_else(|| cap.name("sq"))
        .or_else(|| cap.name("bare"))
        .map_or("", |m| m.as_str())
        .trim();
    JS_SCRIPT_TYPES
        .iter()
        .any(|js_type| value.eq_ignore_ascii_case(js_type))
}

#[cfg(all(test, not(miri)))]
mod tests {
    use super::holds_inline_code;

    #[test]
    fn javascript_types_hold_inline_code() {
        for attrs in [
            "",
            " is:inline",
            " define:vars={{ a }}",
            r#" type="module""#,
            " type='text/javascript'",
            " type=module",
            r#" TYPE="Text/JavaScript""#,
            r#" type="text/partytown""#,
        ] {
            assert!(holds_inline_code(attrs), "{attrs:?}");
        }
    }

    #[test]
    fn data_types_and_external_sources_hold_no_inline_code() {
        for attrs in [
            r#" type="application/ld+json""#,
            r#" type="application/json""#,
            r#" type="text/x-template""#,
            r#" src="/app.js""#,
            r#" type="module" src="./app.ts""#,
        ] {
            assert!(!holds_inline_code(attrs), "{attrs:?}");
        }
    }
}
