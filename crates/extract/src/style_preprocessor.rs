//! The packages that a bundler loads to compile a stylesheet. No source file
//! imports them.

use fallow_types::extract::ModuleInfo;

use crate::sfc::SfcStyle;

/// The package that compiles the stylesheets with `syntax`, a file extension or
/// the `lang` of a `<style>` block.
///
/// Sass has no entry, because the tooling catalogue always credits it.
#[must_use]
pub fn package_of_syntax(syntax: &str) -> Option<&'static str> {
    match syntax {
        "less" => Some("less"),
        "styl" | "stylus" => Some("stylus"),
        _ => None,
    }
}

/// Record the packages that compile the `<style lang>` blocks of a component.
pub(crate) fn record_block_packages(styles: &[SfcStyle], module: &mut ModuleInfo) {
    let mut packages: Vec<String> = styles
        .iter()
        .filter_map(|style| package_of_syntax(style.lang.as_deref()?))
        .map(str::to_owned)
        .collect();
    if packages.is_empty() {
        return;
    }
    packages.sort_unstable();
    packages.dedup();
    module.update_package_facts(|facts| {
        facts.style_preprocessor_packages = packages.into_boxed_slice();
    });
}
