//! Dependency credit for imports that resolve, or point, into `node_modules`.

use std::path::{Component, Path, PathBuf};

use serde_json::Value;

use super::fallbacks::{
    alias_match_remainder, applicable_path_aliases, extract_package_name_from_node_modules_path,
    is_declaration_file_name,
};
use super::path_info::{
    extract_package_name, is_bare_specifier, is_path_alias, is_valid_package_name,
};
use super::specifier::{local_tsconfig_chain, merged_tsconfig_cached, select_path_alias};
use super::types::ResolveContext;
use crate::read_trace::TracedPath;

/// Return the workspace package that a direct bare import reached through its
/// install link.
///
/// npm, yarn and pnpm link a workspace package into `node_modules`, so an
/// import such as `@acme/lib/x` resolves to the source file of the package.
/// Node.js uses the first `node_modules/@acme/lib` in the ancestor directories
/// of the importing file. The package receives the credit only when that link
/// points at the workspace package root and the resolved file is inside it. An
/// import that only a tsconfig `paths` alias or a bundler alias resolves has no
/// such link, so it keeps its plain internal edge.
///
/// A dependency can install a workspace package under another name
/// (`"aliased": "workspace:@acme/lib@*"`, `"aliased": "file:../lib"`). No
/// workspace package has that name, so the link itself then gives the package
/// root. The importing package must declare the name.
pub(super) fn installed_workspace_package_target(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    specifier: &str,
    resolved_file: &Path,
) -> Option<String> {
    let name = package_usage_name_for_external_bare_specifier(specifier)?;
    let workspace_root = ctx.workspace_roots.get(name.as_str()).copied();
    if workspace_root.is_none() && !ctx.package_manifests.declares_dependency(from_file, &name) {
        return None;
    }
    let resolved = ctx
        .canonicalize_cache
        .get(resolved_file)
        .unwrap_or_else(|| resolved_file.to_path_buf());
    if workspace_root.is_some_and(|root| !resolved.starts_with(root)) {
        return None;
    }
    let installed = fallow_io::audit_snapshot::lookup_parents(from_file).find_map(|dir| {
        ctx.canonicalize_cache
            .get(&dir.join("node_modules").join(&name))
    })?;
    workspace_root
        .map_or_else(
            || resolved.starts_with(&installed),
            |root| installed == root,
        )
        .then_some(name)
}

/// Package-usage key for an import from `from_file` that resolved into
/// `node_modules`.
///
/// A specifier that a `paths` entry of the nearest tsconfig maps into the
/// resolved package is an alias, as in TypeScript, where the mapping wins over
/// a real package of the same name. See
/// [`package_usage_name_for_resolved_package`].
pub(super) fn package_usage_name_for_import(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    specifier: &str,
    resolved_path: &Path,
) -> Option<String> {
    package_usage_name_for_resolved_package(specifier, resolved_path, |resolved_package| {
        nearest_tsconfig_alias_targets(ctx, from_file, specifier)
            .iter()
            .filter_map(|target| node_modules_package_root(target))
            .any(|(name, _)| name == resolved_package)
    })
}

/// Package-usage key for an import that resolved into `node_modules`.
///
/// pnpm can install a package under a declared name (e.g. `unstorage`) symlinked
/// to a `.pnpm` store whose inner package has a different "source" name (e.g.
/// `unstorage-nightly`). For a plain bare specifier we credit the declared import
/// name so `unused-dependency` / `unlisted-dependency` accounting matches what the
/// user wrote in `package.json`, not the on-disk source package. Path aliases that
/// happen to be bare (Node.js `#imports`, `~/`, `@/`, PascalCase scopes) are
/// excluded: they can map to an external package whose real name is only
/// recoverable from the resolved path, so they keep the resolved-package name.
/// The same holds when `alias_targets_package` reports that a tsconfig `paths`
/// target lies in the resolved package. A `paths` entry onto a declaration file
/// maps types only, so the runtime import keeps the declared name. Returns `None`
/// when the path is not inside a `node_modules` directory.
pub(super) fn package_usage_name_for_resolved_package(
    specifier: &str,
    resolved_path: &Path,
    alias_targets_package: impl FnOnce(&str) -> bool,
) -> Option<String> {
    let resolved_package = extract_package_name_from_node_modules_path(resolved_path)?;
    if !is_bare_specifier(specifier) || is_path_alias(specifier) {
        return Some(resolved_package);
    }
    let is_declaration = resolved_path
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(is_declaration_file_name);
    if !is_declaration && alias_targets_package(&resolved_package) {
        return Some(resolved_package);
    }
    Some(extract_package_name(specifier))
}

/// Package-usage key for a valid bare package specifier whose resolved file
/// canonicalized outside the analyzed root before a `node_modules` segment could
/// be observed. This preserves dependency accounting for pnpm workspace symlinks
/// when users analyze a workspace package directly.
pub(super) fn package_usage_name_for_external_bare_specifier(specifier: &str) -> Option<String> {
    if !is_bare_specifier(specifier) || is_path_alias(specifier) {
        return None;
    }
    if specifier.starts_with('@') && specifier.split('/').nth(1).is_none_or(str::is_empty) {
        return None;
    }

    let package_name = extract_package_name(specifier);
    is_valid_package_name(&package_name).then_some(package_name)
}

/// Package behind an unresolved tsconfig `paths` alias whose target lies in a
/// `node_modules` package that is not installed. See
/// [`uninstalled_alias_target_package`].
pub(super) fn uninstalled_tsconfig_alias_target_package(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    specifier: &str,
) -> Option<String> {
    uninstalled_alias_target_package(
        specifier,
        &nearest_tsconfig_alias_targets(ctx, from_file, specifier),
    )
}

/// Package behind an unresolved project-wide path alias whose replacement lies
/// in a `node_modules` package.
///
/// The project-wide alias table also holds the tsconfig `paths` of every
/// workspace. A `"react": ["./node_modules/@types/react"]` entry in one
/// workspace then matches the `react` imports of all workspaces. TypeScript
/// applies `paths` only to the files of its own project, so for an importer
/// outside the directory that holds the target `node_modules`, the specifier
/// keeps its own package name. For an importer inside that directory, the
/// alias applies. When that `node_modules` directory does not exist,
/// dependencies are not installed, and the import is a package import. When it
/// exists, the alias is broken and this returns `None`.
pub(super) fn uninstalled_plugin_alias_target_package(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    specifier: &str,
) -> Option<String> {
    let (name, package_root) = applicable_path_aliases(ctx, from_file, specifier)
        .into_iter()
        .filter_map(|(prefix, replacement)| {
            let remainder = alias_match_remainder(specifier, prefix)?;
            Some(
                ctx.root
                    .join(replacement)
                    .join(remainder.trim_start_matches('/')),
            )
        })
        .find_map(|target| node_modules_package_root(&target))?;
    let node_modules = package_root
        .ancestors()
        .find(|dir| dir.file_name().is_some_and(|name| name == "node_modules"))?;
    if !from_file.starts_with(node_modules.parent()?) {
        return declared_package_name(specifier);
    }
    if node_modules.traced_is_dir() {
        return None;
    }
    alias_target_credit(specifier, name)
}

/// Package that gets the credit for an alias whose first `node_modules` target,
/// in the order that the resolver tries them, is a package that is not
/// installed. When that package directory exists, the import is a real broken
/// import and this returns `None`.
fn uninstalled_alias_target_package(specifier: &str, targets: &[PathBuf]) -> Option<String> {
    let (name, package_root) = targets
        .iter()
        .find_map(|target| node_modules_package_root(target))?;
    if package_root.traced_is_dir() {
        return None;
    }
    alias_target_credit(specifier, name)
}

/// Credit for an alias onto the package `target`. An `@types` target maps
/// types only, so the credit goes to the package of the specifier, as for an
/// installed `@types` target. This is true only when the `@types` package
/// belongs to that package (`@types/react` for `react`, `@types/scope__pkg`
/// for `@scope/pkg`). Another `@types` target gives no credit.
fn alias_target_credit(specifier: &str, target: String) -> Option<String> {
    if !target.starts_with("@types/") {
        return Some(target);
    }
    let declared = declared_package_name(specifier)?;
    (types_package_name(&declared) == target).then_some(declared)
}

/// The companion package for a plain or scoped package name.
pub(super) fn types_package_name(package: &str) -> String {
    match package.strip_prefix('@') {
        Some(scoped) => format!("@types/{}", scoped.replacen('/', "__", 1)),
        None => format!("@types/{package}"),
    }
}

/// Package name of a bare specifier, when it is a valid package name.
fn declared_package_name(specifier: &str) -> Option<String> {
    let declared = extract_package_name(specifier);
    (is_bare_specifier(specifier) && is_valid_package_name(&declared)).then_some(declared)
}

/// Expanded `paths` targets for `specifier` from the nearest tsconfig with
/// `paths`, from the one pattern that `try_tsconfig_paths_from_config`
/// selects. The catch-all pattern `*` never counts as an alias.
pub(super) fn nearest_tsconfig_alias_targets(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    specifier: &str,
) -> Vec<PathBuf> {
    let chain = local_tsconfig_chain(ctx, from_file);
    let Some(merged) = chain
        .iter()
        .filter_map(|tsconfig_path| merged_tsconfig_cached(ctx, tsconfig_path))
        .find(|merged| merged.paths().is_some())
    else {
        return Vec::new();
    };
    let Some(tsconfig_paths) = merged.paths() else {
        return Vec::new();
    };
    let Some((pattern, capture, targets)) = select_path_alias(tsconfig_paths.patterns, specifier)
    else {
        return Vec::new();
    };
    let Some(targets) = targets.as_array().filter(|_| pattern != "*") else {
        return Vec::new();
    };
    let targets: Vec<String> = targets
        .iter()
        .filter_map(Value::as_str)
        .map(|target| target.replacen('*', capture, 1))
        .collect();
    tsconfig_paths
        .base_dirs()
        .flat_map(|base| {
            targets
                .iter()
                .filter_map(|target| merged.resolve_path(target, base))
                .collect::<Vec<_>>()
        })
        .collect()
}

/// Package name and package directory for a path that goes through
/// `node_modules/<name>` or `node_modules/@scope/<name>`.
fn node_modules_package_root(path: &Path) -> Option<(String, PathBuf)> {
    let name = extract_package_name_from_node_modules_path(path)?;
    let components: Vec<Component<'_>> = path.components().collect();
    let node_modules = components
        .iter()
        .rposition(|component| *component == Component::Normal("node_modules".as_ref()))?;
    let end = node_modules + 1 + name.split('/').count();
    let root = components.get(..end)?.iter().collect();
    Some((name, root))
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::{
        node_modules_package_root, package_usage_name_for_external_bare_specifier,
        package_usage_name_for_resolved_package, uninstalled_alias_target_package,
    };

    #[test]
    fn tsconfig_alias_credits_the_resolved_package() {
        let resolved = Path::new("/p/node_modules/@acme/theme/src/components/shared/button.ts");
        assert_eq!(
            package_usage_name_for_resolved_package("@components/shared/button", resolved, |_| {
                true
            }),
            Some("@acme/theme".to_string()),
        );
        assert_eq!(
            package_usage_name_for_resolved_package("@components/shared/button", resolved, |_| {
                false
            }),
            Some("@components/shared".to_string()),
        );
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn uninstalled_alias_target_credits_the_matching_package() {
        let target = |path: &str| vec![PathBuf::from(path)];
        assert_eq!(
            uninstalled_alias_target_package("lodash", &target("/missing/node_modules/lodash-es")),
            Some("lodash-es".to_string()),
        );
        assert_eq!(
            uninstalled_alias_target_package(
                "react",
                &target("/missing/node_modules/@types/react")
            ),
            Some("react".to_string()),
        );
        assert_eq!(
            uninstalled_alias_target_package(
                "@scope/pkg/sub",
                &target("/missing/node_modules/@types/scope__pkg/sub"),
            ),
            Some("@scope/pkg".to_string()),
        );
        assert_eq!(
            uninstalled_alias_target_package(
                "foo/x",
                &target("/missing/node_modules/@types/bar/x")
            ),
            None,
            "an @types target of another package gives no credit"
        );
        assert_eq!(
            uninstalled_alias_target_package("app/x", &target("/missing/src/x")),
            None
        );
    }

    #[test]
    fn tsconfig_alias_onto_declaration_file_keeps_the_declared_name() {
        let resolved = Path::new("/p/node_modules/@types/react/index.d.ts");
        assert_eq!(
            package_usage_name_for_resolved_package("react", resolved, |_| true),
            Some("react".to_string()),
        );
    }

    #[test]
    fn node_modules_package_root_stops_at_the_package_directory() {
        assert_eq!(
            node_modules_package_root(Path::new(
                "/p/docs/.vitepress/../node_modules/@acme/theme/src/assets/icons"
            )),
            Some((
                "@acme/theme".to_string(),
                PathBuf::from("/p/docs/.vitepress/../node_modules/@acme/theme"),
            )),
        );
        assert_eq!(
            node_modules_package_root(Path::new("/p/node_modules/lodash/fp")),
            Some((
                "lodash".to_string(),
                PathBuf::from("/p/node_modules/lodash")
            )),
        );
        assert_eq!(node_modules_package_root(Path::new("/p/src/x.ts")), None);
    }

    #[test]
    fn package_usage_name_prefers_declared_name_for_bare_specifiers() {
        // pnpm source alias: declared `unstorage` resolved into a `.pnpm` store dir
        // whose inner package is `unstorage-nightly`. Credit the declared name.
        let resolved = Path::new(
            "/p/node_modules/.pnpm/unstorage-nightly@2.0.0/node_modules/unstorage-nightly",
        );
        assert_eq!(
            package_usage_name_for_resolved_package("unstorage", resolved, |_| false),
            Some("unstorage".to_string()),
        );

        // Scoped subpath bare specifier reduces to the package name.
        let resolved_scoped =
            Path::new("/p/node_modules/.pnpm/@jsr+std__csv@1.0.6/node_modules/@jsr/std__csv");
        assert_eq!(
            package_usage_name_for_resolved_package("@std/csv/stringify", resolved_scoped, |_| {
                false
            }),
            Some("@std/csv".to_string()),
        );

        // Common case (declared name == source name) is unchanged.
        let resolved_plain = Path::new("/p/node_modules/lodash");
        assert_eq!(
            package_usage_name_for_resolved_package("lodash", resolved_plain, |_| { false }),
            Some("lodash".to_string()),
        );

        // Path aliases that are bare (Node.js `#imports`) must NOT be credited as the
        // package name: they can map to an external package whose real name is only on
        // the resolved path. Keep the resolved-package name instead.
        let resolved_import_map = Path::new("/p/node_modules/polyfill-pkg/index.js");
        assert_eq!(
            package_usage_name_for_resolved_package("#polyfill", resolved_import_map, |_| false),
            Some("polyfill-pkg".to_string()),
        );

        // Not under node_modules: no package-usage credit.
        assert_eq!(
            package_usage_name_for_resolved_package("unstorage", Path::new("/p/src/x.ts"), |_| {
                false
            }),
            None,
        );
    }

    #[test]
    fn external_bare_specifier_package_usage_credits_declared_package() {
        assert_eq!(
            package_usage_name_for_external_bare_specifier("@mre/shared"),
            Some("@mre/shared".to_string()),
        );
        assert_eq!(
            package_usage_name_for_external_bare_specifier("@mre/shared/subpath"),
            Some("@mre/shared".to_string()),
        );
        assert_eq!(package_usage_name_for_external_bare_specifier("@mre"), None,);
        assert_eq!(
            package_usage_name_for_external_bare_specifier("#polyfill"),
            None,
        );
        assert_eq!(
            package_usage_name_for_external_bare_specifier("@/shared"),
            None,
        );
    }
}
