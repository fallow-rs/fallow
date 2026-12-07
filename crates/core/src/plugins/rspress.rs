//! rspress documentation framework plugin.
//!
//! rspress (Rsbuild / Rspack ecosystem) exposes its theme layer through the
//! `@theme` build-time virtual module, mirroring Docusaurus. Importing
//! `@theme` or a `@theme/<component>` subpath from docs/source resolves at
//! build time and is not an npm package, so the plugin contributes the prefix
//! to suppress false `unlisted-dependency` / `unresolved-import` findings.

use super::Plugin;

const ENABLERS: &[&str] = &["rspress", "@rspress/"];

/// Virtual module prefixes provided by rspress at build time.
/// `@theme/` exposes the active theme's components; `@theme-original/` is the
/// swizzle escape hatch for extending the default theme (same convention as
/// Docusaurus). The trailing slash also covers the bare `@theme` import via the
/// exact-bare branch of `matches_virtual_prefix`.
const VIRTUAL_MODULE_PREFIXES: &[&str] = &["@theme/", "@theme-original/"];

define_plugin! {
    struct RspressPlugin => "rspress",
    enablers: ENABLERS,
    virtual_module_prefixes: VIRTUAL_MODULE_PREFIXES,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analyze::matches_virtual_prefix;

    #[test]
    fn theme_prefix_covers_bare_and_subpath_imports() {
        let prefixes = RspressPlugin.virtual_module_prefixes();
        assert!(
            prefixes
                .iter()
                .any(|prefix| matches_virtual_prefix(prefix, "@theme"))
        );
        assert!(
            prefixes
                .iter()
                .any(|prefix| matches_virtual_prefix(prefix, "@theme/Layout"))
        );
        assert!(
            prefixes
                .iter()
                .any(|prefix| matches_virtual_prefix(prefix, "@theme-original/Layout"))
        );
        assert!(
            !prefixes
                .iter()
                .any(|prefix| matches_virtual_prefix(prefix, "@theme-ui/core"))
        );
    }
}
