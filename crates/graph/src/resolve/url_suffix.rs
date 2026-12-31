//! Query and fragment suffixes of import specifiers (`./a.css?inline`,
//! `pkg/a.wasm?url`, `./page.html#top`).

use std::path::Path;

use fallow_types::extract::StyleImport;

use super::path_info::is_valid_package_name;
use super::types::{ResolveContext, ResolveResult};
use super::workspace_alias::resolve_failed_bare_package_specifier;
use crate::read_trace::TracedPath;

/// Return the specifier without its query string or hash fragment.
pub(super) fn strip_url_suffix(specifier: &str) -> &str {
    specifier
        .find(['?', '#'])
        .map_or(specifier, |idx| &specifier[..idx])
}

/// Whether the query of the specifier has the `url` parameter, which makes Vite
/// import the URL of the file instead of its contents.
pub(super) fn has_url_query(specifier: &str) -> bool {
    specifier
        .split_once('?')
        .is_some_and(|(_, query)| query.split('&').any(|parameter| parameter == "url"))
}

/// Return the path part of a bare specifier with a query string.
///
/// Bundlers strip the query before they resolve the path. Vite uses `?url`,
/// `?raw` and `?worker`, and bundler plugins define their own queries, for
/// example the esbuild `?binary` loader. The query name does not change
/// which package the path belongs to, so any non-empty query qualifies.
pub(super) fn strip_bare_query(specifier: &str) -> Option<&str> {
    let (base, query) = specifier.split_once('?')?;
    (!base.is_empty() && !query.is_empty()).then_some(base)
}

/// Classify a bare package subpath with a query that the resolver could not
/// resolve.
///
/// The workspace and alias fallbacks run first, the same as for the plain
/// subpath, so a workspace package gets the same result with or without its
/// `node_modules` link. The resolver strips the query, so an installed
/// external package means the file is really missing. When the package is not
/// installed, the import cannot be checked, so it credits the package the
/// same as the plain subpath does. An unresolved result keeps the full
/// specifier, so the report and `ignoreUnresolvedImports` match the text in
/// the source file.
pub(super) fn resolve_failed_bare_query_specifier(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    specifier: &str,
    base: &str,
    style: StyleImport,
    matches_tsconfig_path_alias: bool,
) -> ResolveResult {
    if !is_valid_package_name(base) {
        return ResolveResult::Unresolvable(specifier.to_string());
    }
    match resolve_failed_bare_package_specifier(
        ctx,
        from_file,
        base,
        style,
        matches_tsconfig_path_alias,
    ) {
        ResolveResult::Unresolvable(_) => ResolveResult::Unresolvable(specifier.to_string()),
        ResolveResult::NpmPackage(package_name)
            if is_package_installed(from_file, &package_name) =>
        {
            ResolveResult::Unresolvable(specifier.to_string())
        }
        resolved => resolved,
    }
}

/// First `node_modules/<package_name>` directory in an ancestor of `from_file`,
/// matching the lookup order of Node and the resolver.
pub(super) fn installed_package_dir(
    from_file: &Path,
    package_name: &str,
) -> Option<std::path::PathBuf> {
    fallow_io::audit_snapshot::lookup_ancestors(from_file)
        .skip(1)
        .map(|dir| dir.join("node_modules").join(package_name))
        .find(|candidate| candidate.traced_is_dir())
}

/// True when a `node_modules` directory in an ancestor of `from_file` holds
/// the package, which is the lookup that Node and the resolver do.
fn is_package_installed(from_file: &Path, package_name: &str) -> bool {
    installed_package_dir(from_file, package_name).is_some()
}

#[cfg(test)]
mod tests {
    use super::{has_url_query, is_package_installed, strip_bare_query, strip_url_suffix};

    #[test]
    fn strip_url_suffix_removes_query_string() {
        assert_eq!(strip_url_suffix("./style.css?inline"), "./style.css");
    }

    #[test]
    fn strip_url_suffix_removes_hash_fragment() {
        assert_eq!(strip_url_suffix("./page.html#section"), "./page.html");
    }

    #[test]
    fn strip_url_suffix_passes_through_plain_specifier() {
        assert_eq!(strip_url_suffix("react"), "react");
    }

    #[test]
    fn has_url_query_needs_the_whole_parameter() {
        assert!(has_url_query("/a.js?url"));
        assert!(has_url_query("/a.js?no-inline&url"));
        assert!(!has_url_query("/a.js?urls"));
        assert!(!has_url_query("/a.js?raw"));
        assert!(!has_url_query("/url"));
    }

    #[test]
    fn strip_bare_query_accepts_any_non_empty_query() {
        assert_eq!(strip_bare_query("pkg/a.wasm?url"), Some("pkg/a.wasm"));
        assert_eq!(strip_bare_query("pkg/w.js?worker&inline"), Some("pkg/w.js"));
        assert_eq!(strip_bare_query("pkg/a.wasm?binary"), Some("pkg/a.wasm"));
        assert_eq!(strip_bare_query("pkg/a.js?url&custom"), Some("pkg/a.js"));
        assert_eq!(strip_bare_query("pkg/a.js"), None);
        assert_eq!(strip_bare_query("pkg/a.js?"), None);
        assert_eq!(strip_bare_query("?url"), None);
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn installed_package_is_found_in_an_ancestor_node_modules() {
        let dir = tempfile::tempdir().expect("project");
        let root = dir.path();
        std::fs::create_dir_all(root.join("node_modules/@scope/pkg")).expect("package");
        std::fs::create_dir_all(root.join("apps/web/src")).expect("source");
        let importer = root.join("apps/web/src/index.ts");
        assert!(is_package_installed(&importer, "@scope/pkg"));
        assert!(!is_package_installed(&importer, "other-pkg"));
    }
}
