//! Imports of the `<style>` blocks in an Astro template.

use crate::ModuleInfo;
use crate::sfc::{SfcStyle, merge_style_into_module};
use crate::template_expression_scan::pos_in_ranges;

use super::attrs;
use super::blocks::{Markup, Tag};

/// Astro leaves the body of a block with one of these directives out of the
/// bundle: it ships the block unchanged or replaces the body.
const UNBUNDLED_DIRECTIVES: &[&str] = &["is:inline", "set:html", "set:text"];

/// Record the style imports and asset URLs of each block that Astro bundles.
/// The rules are the same as for a Vue or Svelte `<style>` block. Astro does
/// not bundle a style in a template expression. `expressions` holds the ones
/// that the parser accepted.
pub(super) fn merge_bundled_styles(
    info: &mut ModuleInfo,
    template: &str,
    markup: &Markup,
    template_offset: usize,
    expressions: &[(usize, usize)],
) {
    for block in markup.blocks(Tag::Style) {
        let body = &template[block.body.clone()];
        if block.stays_in_page || body.trim().is_empty() || pos_in_ranges(expressions, block.start)
        {
            continue;
        }
        let attrs = attrs::parse(&template[block.attrs.clone()]);
        if attrs
            .iter()
            .any(|attr| UNBUNDLED_DIRECTIVES.contains(&attr.name))
        {
            continue;
        }
        let style = SfcStyle {
            body: body.to_owned(),
            lang: attrs
                .iter()
                .find(|attr| attr.name == "lang")
                .and_then(attrs::Attr::text)
                .map(str::to_ascii_lowercase),
            src: None,
            src_span: None,
            byte_offset: template_offset + block.body.start,
        };
        merge_style_into_module(&style, info);
    }
}
