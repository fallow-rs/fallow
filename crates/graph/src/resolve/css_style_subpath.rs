//! Plain-CSS bare stylesheet subpath classification and relative fallback.

use std::path::Path;

use fallow_types::extract::StyleImport;

use super::fallbacks::normalize_path_lexically;
use super::path_info::{extract_package_name, is_bare_specifier, is_valid_package_name};
use super::root_relative::{BundledSyntax, resolve_existing_file, stylesheet_names};
use super::specifier::resolve_specifier;
use super::style_context::{StyleLookup, style_lookup, try_css_named_package};
use super::types::{ResolveContext, ResolveResult};
use super::url_suffix::{installed_package_dir, strip_url_suffix};
use super::workspace_alias::{aliased_specifier, resolve_failed_bare_package_specifier};

/// Whether the CSS step of the bundler reads this bare stylesheet subpath.
pub(super) fn is_plain_css_subpath(specifier: &str, from_file: &Path, style: StyleImport) -> bool {
    style_lookup(style, from_file) == StyleLookup::Css && is_bare_style_subpath(specifier)
}

fn is_bare_style_subpath(specifier: &str) -> bool {
    is_bare_specifier(specifier)
        && specifier.contains('/')
        && Path::new(specifier)
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| {
                ext.eq_ignore_ascii_case("css")
                    || ext.eq_ignore_ascii_case("scss")
                    || ext.eq_ignore_ascii_case("sass")
                    || ext.eq_ignore_ascii_case("less")
            })
}

pub(super) fn is_bare_style_package_reference(specifier: &str) -> bool {
    if !is_bare_specifier(specifier) {
        return false;
    }

    is_bare_style_subpath(specifier) || extract_package_name(specifier) == specifier
}

/// The file next to the stylesheet that an import of the CSS step of a bundler
/// names. A package and a `.scss` file with the same name come later or never.
///
/// webpack also reads the index file of a directory.
pub(super) fn try_css_file(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    specifier: &str,
    style: StyleImport,
) -> Option<ResolveResult> {
    let is_path = specifier.starts_with('.') || is_bare_specifier(specifier);
    if !is_path || !matches!(style, StyleImport::Css | StyleImport::CssName) {
        return None;
    }
    let target = normalize_path_lexically(&from_file.parent()?.join(strip_url_suffix(specifier)));
    stylesheet_names(&target, BundledSyntax::Css)
        .into_iter()
        .chain([target.join("index.css")])
        .find_map(|path| resolve_existing_file(ctx, &path))
}

/// The file next to the stylesheet that a bare subpath names, or the package that
/// a bare name names.
pub(super) fn try_css_fallbacks(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    specifier: &str,
    style: StyleImport,
) -> Option<ResolveResult> {
    try_css_relative_subpath_fallback(ctx, from_file, specifier, style)
        .or_else(|| try_css_named_package(ctx, from_file, specifier, style))
}

fn try_css_relative_subpath_fallback(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    specifier: &str,
    style: StyleImport,
) -> Option<ResolveResult> {
    if !is_plain_css_subpath(specifier, from_file, style) {
        return None;
    }

    let relative = format!("./{specifier}");
    match resolve_specifier(ctx, from_file, &relative, style) {
        ResolveResult::Unresolvable(_) => None,
        result => Some(result),
    }
}

/// Classify a bare stylesheet subpath in a plain `.css` file after both
/// `node_modules` and `./<specifier>` lookups missed.
///
/// CSS `@import "components/missing.css"` keeps its bare form during extraction
/// so package subpaths (`tailwindcss/theme.css`) can try `node_modules` first.
/// Installed non-workspace packages with a missing subpath stay unresolved,
/// workspace subpaths keep their internal resolution, and remaining external
/// package candidates receive credit only when an enclosing `package.json`
/// declares them.
pub(super) fn resolve_failed_css_style_subpath(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    specifier: &str,
    matches_tsconfig_path_alias: bool,
) -> ResolveResult {
    if !is_valid_package_name(specifier)
        || is_installed_non_workspace_package(ctx, from_file, specifier)
    {
        return ResolveResult::Unresolvable(specifier.to_string());
    }
    match resolve_failed_bare_package_specifier(
        ctx,
        from_file,
        specifier,
        StyleImport::None,
        matches_tsconfig_path_alias,
    ) {
        ResolveResult::NpmPackage(package_name)
            if ctx
                .package_manifests
                .declares_dependency(from_file, &package_name) =>
        {
            ResolveResult::NpmPackage(package_name)
        }
        ResolveResult::NpmPackage(_) | ResolveResult::CommonJsNpmPackage(_) => {
            ResolveResult::Unresolvable(specifier.to_string())
        }
        resolved => resolved,
    }
}

fn is_installed_non_workspace_package(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    specifier: &str,
) -> bool {
    let raw_pkg = extract_package_name(specifier);
    let target_pkg = aliased_specifier(ctx, from_file, specifier)
        .map_or_else(|| raw_pkg.clone(), |aliased| extract_package_name(&aliased));
    let project_root = project_package_canonical_root(ctx, &target_pkg);
    if ctx.resolver.options().yarn_pnp {
        return project_root.is_none();
    }
    let Some(installed_dir) = installed_package_dir(from_file, &raw_pkg) else {
        return false;
    };
    project_root.is_none_or(|ws_root| {
        ctx.canonicalize_cache.get(&installed_dir).as_deref() != Some(ws_root)
    })
}

fn project_package_canonical_root<'a>(
    ctx: &'a ResolveContext<'_>,
    package_name: &str,
) -> Option<&'a Path> {
    ctx.workspace_roots.get(package_name).copied().or_else(|| {
        ctx.package_manifests
            .iter()
            .find(|manifest| manifest.name.as_deref() == Some(package_name))
            .map(|manifest| manifest.canonical_root.as_path())
    })
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use fallow_types::extract::StyleImport;

    use super::{is_bare_style_package_reference, is_bare_style_subpath, is_plain_css_subpath};

    #[test]
    fn is_plain_css_subpath_reads_the_syntax_of_the_import() {
        for (importer, style, expected) in [
            ("main.css", StyleImport::Css, true),
            ("Card.vue", StyleImport::Css, true),
            ("main.less", StyleImport::Css, true),
            ("main.scss", StyleImport::Sass, false),
            ("main.ts", StyleImport::None, false),
        ] {
            let actual = is_plain_css_subpath("kit/theme.css", Path::new(importer), style);
            assert_eq!(actual, expected, "{importer}");
        }
    }

    #[test]
    fn is_bare_style_subpath_matches_package_with_css_subpath() {
        assert!(is_bare_style_subpath(
            "bootstrap/dist/css/bootstrap.min.css"
        ));
        assert!(is_bare_style_subpath("@fontsource/roboto/400.css"));
    }

    #[test]
    fn is_bare_style_subpath_rejects_bare_package_root() {
        assert!(!is_bare_style_subpath("bootstrap"));
    }

    #[test]
    fn is_bare_style_subpath_rejects_relative_path() {
        assert!(!is_bare_style_subpath("./local.css"));
    }

    #[test]
    fn is_bare_style_package_reference_accepts_bare_root() {
        assert!(is_bare_style_package_reference("bootstrap"));
    }

    #[test]
    fn is_bare_style_package_reference_rejects_relative_specifier() {
        assert!(!is_bare_style_package_reference("./styles.css"));
    }

    #[test]
    fn is_bare_style_subpath_scss_extension_matches() {
        assert!(is_bare_style_subpath("bootstrap/scss/bootstrap.scss"));
    }

    #[test]
    fn is_bare_style_subpath_sass_extension_matches() {
        assert!(is_bare_style_subpath("bulma/sass/helpers/index.sass"));
    }

    #[test]
    fn is_bare_style_subpath_less_extension_matches() {
        assert!(is_bare_style_subpath("antd/lib/style/index.less"));
    }
}
