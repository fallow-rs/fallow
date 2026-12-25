//! Plain-CSS bare stylesheet subpath classification and relative fallback.

use std::path::Path;

use fallow_types::extract::StyleImport;

use super::path_info::{extract_package_name, is_bare_specifier, is_valid_package_name};
use super::specifier::resolve_specifier;
use super::style_context::{StyleLookup, style_lookup};
use super::types::{ResolveContext, ResolveResult};
use super::url_suffix::installed_package_dir;
use super::workspace_alias::{aliased_specifier, resolve_failed_bare_package_specifier};

pub(super) fn is_plain_css_file(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext == "css")
}

pub(super) fn is_bare_style_subpath(specifier: &str) -> bool {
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

/// Try the other meaning of a stylesheet name after its first lookup missed: the
/// package for `./animate.css`, and the local file for `components/button.css`.
pub(super) fn try_css_bare_name_fallback(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    specifier: &str,
    style: StyleImport,
) -> Option<ResolveResult> {
    try_css_named_package_fallback(ctx, from_file, specifier, style)
        .or_else(|| try_css_relative_subpath_fallback(ctx, from_file, specifier, style))
}

fn try_css_relative_subpath_fallback(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    specifier: &str,
    style: StyleImport,
) -> Option<ResolveResult> {
    if !is_plain_css_file(from_file) || !is_bare_style_subpath(specifier) {
        return None;
    }

    let relative = format!("./{specifier}");
    match resolve_specifier(ctx, from_file, &relative, style) {
        ResolveResult::Unresolvable(_) => None,
        result => Some(result),
    }
}

/// Resolve a plain CSS import of a package whose name ends in a stylesheet
/// extension, such as `animate.css`.
///
/// `normalize_css_import_path` writes the bare name as `./animate.css`. Vite
/// reads the file next to the stylesheet first and the package next, so this
/// runs after the file lookup missed. Only a name that an enclosing
/// `package.json` declares counts, so a missing file stays unresolved.
fn try_css_named_package_fallback(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    specifier: &str,
    style: StyleImport,
) -> Option<ResolveResult> {
    if style_lookup(style, from_file) != StyleLookup::Css {
        return None;
    }
    let name = specifier.strip_prefix("./")?;
    if name.contains('/')
        || !is_valid_package_name(name)
        || !ctx.package_manifests.declares_dependency(from_file, name)
    {
        return None;
    }
    match resolve_specifier(ctx, from_file, name, style) {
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

    use super::{is_bare_style_package_reference, is_bare_style_subpath, is_plain_css_file};

    #[test]
    fn is_plain_css_file_matches_only_css_extension() {
        assert!(is_plain_css_file(Path::new("main.css")));
        assert!(!is_plain_css_file(Path::new("main.scss")));
        assert!(!is_plain_css_file(Path::new("main.ts")));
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
