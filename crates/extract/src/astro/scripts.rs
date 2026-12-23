//! The scripts in an Astro template: which ones Astro bundles, and the health
//! complexity of the inline ones.
//!
//! Astro bundles a plain `<script>` and ships an `is:inline` or `define:vars`
//! script unchanged. Both kinds are client code that the project owns, so the
//! functions in each block get the same scores as the functions of a Vue or
//! Svelte `<script>` block. A block that loads an external file (`src`) or that
//! holds data instead of code (`type="application/ld+json"`) has no score.

use crate::sfc::SfcScriptFlags;

use oxc_span::SourceType;

use fallow_types::extract::FunctionComplexity;

use super::attrs::{self, AttrValue};
use crate::sfc::SfcScript;

/// Where the code of a script tag comes from, for the import graph.
pub(super) enum ScriptSource<'a> {
    /// Every Astro version bundles the body.
    Bundled,
    /// `<script type="module">`: Astro 7 bundles the body. Older versions ship
    /// it unchanged.
    Module,
    /// Astro bundles the file at this `src`. The position is in the attributes.
    File(&'a str, usize),
    /// Astro ships the tag unchanged.
    Page,
}

/// Astro bundles a script with no attribute, with only a `src`, or with only
/// `type="module"`. `hoist` is the deprecated opt-in of Astro before 7, which
/// allows other attributes.
pub(super) fn source_of(attrs: &str) -> ScriptSource<'_> {
    let attrs = attrs::parse(attrs);
    let is_hoisted = attrs.iter().any(|attr| attr.name == "hoist");
    let src = attrs.iter().find(|attr| attr.name == "src");
    if attrs.len() > 1 && !is_hoisted {
        return ScriptSource::Page;
    }
    match src.map(|src| &src.value) {
        Some(AttrValue::Text(text, start)) => ScriptSource::File(text, *start),
        Some(_) => ScriptSource::Page,
        None if is_hoisted => ScriptSource::Bundled,
        None => match attrs.first() {
            None => ScriptSource::Bundled,
            Some(attr) if attr.name == "type" && attr.text() == Some("module") => {
                ScriptSource::Module
            }
            Some(_) => ScriptSource::Page,
        },
    }
}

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
            flags: SfcScriptFlags::IS_TYPESCRIPT,
            byte_offset: offset,
            src: None,
            src_span: None,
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
    let attrs = attrs::parse(attrs);
    if attrs
        .iter()
        .any(|attr| attr.name.eq_ignore_ascii_case("src"))
    {
        return false;
    }
    let Some(script_type) = attrs
        .iter()
        .find(|attr| attr.name.eq_ignore_ascii_case("type"))
    else {
        return true;
    };
    let value = script_type.text().unwrap_or_default().trim();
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
