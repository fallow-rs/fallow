//! Imports of the `<style>` blocks in an Astro template.

use std::sync::LazyLock;

use crate::ModuleInfo;
use crate::sfc::{SfcStyle, merge_style_into_module};

use super::{HTML_COMMENT_RE, STYLE_CLOSE_RE, STYLE_PREFIX_RE, blocks, pos_in_ranges};

/// The `is:inline` directive. Astro ships such a block unchanged, so the
/// browser resolves its `@import` from the page URL.
static IS_INLINE_RE: LazyLock<regex::Regex> =
    LazyLock::new(|| crate::static_regex(r"(?:^|\s)is:inline(?:$|[\s=/])"));

/// The value of the `lang` attribute, which selects the preprocessor.
static LANG_RE: LazyLock<regex::Regex> =
    LazyLock::new(|| crate::static_regex(r#"(?:^|\s)lang\s*=\s*["']?(\w+)"#));

/// Record the style imports and asset URLs of each block that Astro bundles.
/// The rules are the same as for a Vue or Svelte `<style>` block.
pub(super) fn merge_bundled_styles(info: &mut ModuleInfo, template: &str, template_offset: usize) {
    let comment_ranges: Vec<(usize, usize)> = HTML_COMMENT_RE
        .find_iter(template)
        .map(|comment| (comment.start(), comment.end()))
        .collect();
    for block in blocks::scan(template, &STYLE_PREFIX_RE, Some(&STYLE_CLOSE_RE)) {
        let attrs = &template[block.attrs.clone()];
        let body = &template[block.body.clone()];
        if pos_in_ranges(&comment_ranges, block.start)
            || body.trim().is_empty()
            || IS_INLINE_RE.is_match(attrs)
        {
            continue;
        }
        let style = SfcStyle {
            body: body.to_owned(),
            lang: LANG_RE
                .captures(attrs)
                .map(|captures| captures[1].to_owned()),
            src: None,
            src_span: None,
            byte_offset: template_offset + block.body.start,
        };
        merge_style_into_module(&style, info);
    }
}
