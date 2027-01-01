//! One `oxc_resolver` file resolution with the fallbacks that keep it usable:
//! a retry without tsconfig after a tsconfig load error, and a retry without
//! Metro platform extensions after a platform self-resolution.

use std::path::Path;
use std::sync::Arc;

use oxc_resolver::{Resolution, ResolveContext as OxcResolveContext, ResolveError, TsConfig};

use super::react_native::{may_be_platform_self_resolution, without_platform_extensions};
use super::specifier::same_path;
use super::style_context::{StyleLookup, is_style_file};
use super::tsconfig_scope::{ConfigOwner, config_owner, is_editor_only_jsconfig, owner_above_root};
use super::types::ResolveContext;
use crate::read_trace::Resolver;

/// Return `true` for errors raised while loading a tsconfig file (as opposed to
/// errors about the specifier itself). When `resolve_file` fails with one of these,
/// a broken sibling tsconfig is poisoning resolution for the current file, retrying
/// via `resolve(dir, specifier)` bypasses `TsconfigDiscovery::AutoStrict` and restores
/// resolution for everything that does not need path aliases (relative, absolute,
/// bare package specifiers).
///
/// `IOError` and `Json` are included because a malformed or unreadable tsconfig
/// surfaces as one of these. The variants are shared with package.json parsing,
/// but a retry is still safe: if the error really came from the specifier's own
/// resolution, `resolve()` will fail the same way and we fall through to the
/// existing error handling.
pub(super) const fn is_tsconfig_error(err: &ResolveError) -> bool {
    matches!(
        err,
        ResolveError::TsconfigNotFound(_)
            | ResolveError::TsconfigCircularExtend(_)
            | ResolveError::TsconfigSelfReference(_)
            | ResolveError::Json(_)
            | ResolveError::IOError(_)
    )
}

pub(super) enum ResolveFileAttempt {
    Resolved {
        resolution: Resolution,
        used_tsconfig_fallback: bool,
    },
    Failed {
        used_tsconfig_fallback: bool,
    },
}

/// Try `resolve_file` first (honors per-file tsconfig discovery); on a
/// tsconfig-loading failure, retry with `resolve(dir, specifier)` which skips
/// tsconfig entirely. Adds each unique error message to
/// `ResolveContext::tsconfig_errors`, and the caller of the resolution logs them.
///
/// For a stylesheet import, `./theme` means `theme.css`, not a `theme.ts` next to it.
pub(super) fn resolve_file_with_tsconfig_fallback(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    specifier: &str,
    lookup: StyleLookup,
) -> ResolveFileAttempt {
    if let Some(resolver) = ctx
        .style_resolvers
        .for_extensionless(ctx.resolver, lookup, specifier)
    {
        let attempt =
            resolve_file_with_resolver_and_tsconfig_fallback(ctx, resolver, from_file, specifier);
        if let ResolveFileAttempt::Resolved { resolution, .. } = &attempt
            && is_style_file(resolution.path())
        {
            return attempt;
        }
    }
    if lookup != StyleLookup::Script {
        return match resolve_file_with_resolver_and_tsconfig_fallback(
            ctx,
            ctx.style_resolvers
                .fallback(ctx.resolver, lookup, specifier),
            from_file,
            specifier,
        ) {
            ResolveFileAttempt::Resolved {
                resolution,
                used_tsconfig_fallback,
            } if !lookup.accepts_for_specifier(resolution.path(), specifier) => {
                ResolveFileAttempt::Failed {
                    used_tsconfig_fallback,
                }
            }
            attempt => attempt,
        };
    }
    // Most Node-protocol requests resolve externally. One broad attempt
    // preserves that path and tsconfig remaps, including implicit assets.
    // Only successful remaps need the script lookup for directory priority.
    if specifier.starts_with("node:") {
        let broad = resolve_file_with_resolver_and_tsconfig_fallback(
            ctx,
            ctx.resolver,
            from_file,
            specifier,
        );
        if matches!(broad, ResolveFileAttempt::Failed { .. }) {
            return broad;
        }
        let attempt = resolve_file_with_resolver_and_tsconfig_fallback(
            ctx,
            ctx.script_resolver,
            from_file,
            specifier,
        );
        if matches!(attempt, ResolveFileAttempt::Resolved { .. }) {
            return attempt;
        }
        return broad;
    }
    let attempt = resolve_file_with_resolver_and_tsconfig_fallback(
        ctx,
        ctx.script_resolver,
        from_file,
        specifier,
    );
    if matches!(attempt, ResolveFileAttempt::Resolved { .. }) {
        return attempt;
    }
    resolve_file_with_resolver_and_tsconfig_fallback(ctx, ctx.resolver, from_file, specifier)
}

pub(super) fn resolve_file_with_resolver_and_tsconfig_fallback(
    ctx: &ResolveContext<'_>,
    resolver: &Resolver,
    from_file: &Path,
    specifier: &str,
) -> ResolveFileAttempt {
    super::work::note_oxc_resolve(specifier);
    match resolve_file_in_root_checked(ctx, resolver, from_file, specifier) {
        Ok(RootResolution::Resolved(resolution)) => ResolveFileAttempt::Resolved {
            resolution,
            used_tsconfig_fallback: false,
        },
        Ok(RootResolution::NeedsTsconfigFallback) => {
            retry_without_tsconfig(resolver, from_file, specifier)
        }
        Err(err) if is_tsconfig_error(&err) => {
            note_tsconfig_error(ctx, &err);
            retry_without_tsconfig(resolver, from_file, specifier)
        }
        Err(_) => ResolveFileAttempt::Failed {
            used_tsconfig_fallback: false,
        },
    }
}

fn retry_without_tsconfig(
    resolver: &Resolver,
    from_file: &Path,
    specifier: &str,
) -> ResolveFileAttempt {
    let dir = from_file.parent().unwrap_or(from_file);
    super::work::note_oxc_resolve(specifier);
    match resolver.resolve(dir, specifier) {
        Ok(resolution) => ResolveFileAttempt::Resolved {
            resolution,
            used_tsconfig_fallback: true,
        },
        Err(_) => ResolveFileAttempt::Failed {
            used_tsconfig_fallback: true,
        },
    }
}

enum RootResolution {
    Resolved(Resolution),
    /// The loaded tsconfig reported diagnostics (such as a missing or circular
    /// `extends` target). The caller retries without tsconfig and runs the
    /// tsconfig path-alias fallback.
    NeedsTsconfigFallback,
}

/// How the resolver gets the config of one importing file. It depends only on
/// the file, so [`config_lookup`] decides it one time for all its imports.
#[derive(Clone, Debug)]
pub(super) enum ConfigLookup {
    /// `oxc_resolver` discovers the config.
    Discover,
    /// The config at this path applies, and the discovery would not find it.
    Config(Arc<Path>),
    /// No config applies to the file.
    NoConfig,
    /// The config does not load, or it reports diagnostics.
    Broken,
}

/// Resolve `specifier` from `from_file` with the tsconfig discovery of
/// `oxc_resolver`, unless that discovery would go above the analysed root.
///
/// `TsconfigDiscovery::AutoStrict` walks up until a tsconfig contains the file.
/// A project tsconfig that excludes the file does not stop the walk. A tsconfig
/// above the root, for example in an outer checkout that holds this project
/// as a nested worktree, then decides `paths` and `baseUrl`. Its aliases can
/// resolve to files outside the root, and the graph drops those edges (issue
/// #6116). When the root has a tsconfig on the walk from the file and none of
/// them contains the file, this function resolves without tsconfig
/// discovery. The result is the same as when no tsconfig exists above the
/// root, so the `imports` of the nearest `package.json` apply.
///
/// A root with no tsconfig on that walk keeps the tsconfig above it. A
/// workspace package without its own tsconfig, analysed with `--root`, then
/// keeps the `paths` of the monorepo tsconfig.
///
/// The discovery also stops at a `jsconfig.json` that only tunes the editor.
/// `config_owner` skips such a file. When the discovery stops there, this
/// function gives the resolver the config that `config_owner` selected. The
/// `paths` and `rootDirs` of a `tsconfig.json` higher up then stay in effect.
/// A `jsconfig.json` that `config_owner` selects also goes to the resolver
/// directly.
pub(super) fn resolve_file_in_root(
    ctx: &ResolveContext<'_>,
    resolver: &Resolver,
    from_file: &Path,
    specifier: &str,
) -> Result<Resolution, ResolveError> {
    match resolve_file_in_root_checked(ctx, resolver, from_file, specifier)? {
        RootResolution::Resolved(resolution) => Ok(resolution),
        RootResolution::NeedsTsconfigFallback => {
            let dir = from_file.parent().unwrap_or(from_file);
            resolver.resolve(dir, specifier)
        }
    }
}

fn resolve_file_in_root_checked(
    ctx: &ResolveContext<'_>,
    resolver: &Resolver,
    from_file: &Path,
    specifier: &str,
) -> Result<RootResolution, ResolveError> {
    let dir = from_file.parent().unwrap_or(from_file);
    let lookup = ctx
        .tsconfig_cache
        .lookup(from_file, || config_lookup(ctx, resolver, from_file));
    match lookup {
        ConfigLookup::Discover => resolver.resolve_file(from_file, specifier),
        ConfigLookup::NoConfig => resolver.resolve(dir, specifier),
        ConfigLookup::Broken => return Ok(RootResolution::NeedsTsconfigFallback),
        ConfigLookup::Config(path) => {
            let config = resolver
                .resolve_tsconfig(&*path)
                .map_err(load_error_source)?;
            resolver.resolve_with_context(
                dir,
                specifier,
                Some(&config),
                &mut OxcResolveContext::default(),
            )
        }
    }
    .map(RootResolution::Resolved)
}

/// Decide how the resolver gets the config of `from_file`, and record the
/// errors of a broken config.
///
/// Each resolver of an analysis has the same tsconfig discovery, so the
/// decision holds for all of them.
fn config_lookup(ctx: &ResolveContext<'_>, resolver: &Resolver, from_file: &Path) -> ConfigLookup {
    let selected = match config_owner(ctx, from_file) {
        ConfigOwner::Unowned => return ConfigLookup::NoConfig,
        ConfigOwner::Jsconfig(path) => path,
        owner @ (ConfigOwner::Discovered | ConfigOwner::Tsconfig(_)) => {
            let found = resolver.find_tsconfig(from_file);
            if !stops_at_editor_only_jsconfig(ctx, &found) {
                return match found {
                    Ok(Some(config)) => {
                        lookup_unless_broken(ctx, Ok(config), ConfigLookup::Discover)
                    }
                    Err(err @ ResolveError::TsconfigLoadFailed { .. }) => {
                        lookup_unless_broken(ctx, Err(err), ConfigLookup::Discover)
                    }
                    // `resolve_file` returns any other error again.
                    Ok(None) | Err(_) => ConfigLookup::Discover,
                };
            }
            let above = match owner {
                ConfigOwner::Tsconfig(path) => Some(path),
                _ => owner_above_root(ctx, from_file).map(Into::into),
            };
            let Some(path) = above else {
                return ConfigLookup::NoConfig;
            };
            path
        }
    };
    let config = resolver.resolve_tsconfig(&*selected);
    lookup_unless_broken(ctx, config, ConfigLookup::Config(selected))
}

/// `lookup` when `config` is usable. Else record its errors and return
/// [`ConfigLookup::Broken`].
fn lookup_unless_broken(
    ctx: &ResolveContext<'_>,
    config: Result<Arc<TsConfig>, ResolveError>,
    lookup: ConfigLookup,
) -> ConfigLookup {
    match config {
        Ok(config) if !record_tsconfig_diagnostics(ctx, &config) => lookup,
        Ok(_) => ConfigLookup::Broken,
        Err(err) => {
            note_tsconfig_error(ctx, &load_error_source(err));
            ConfigLookup::Broken
        }
    }
}

/// True when the discovery of `oxc_resolver` ended at a `jsconfig.json` that
/// `config_owner` skips.
fn stops_at_editor_only_jsconfig(
    ctx: &ResolveContext<'_>,
    found: &Result<Option<Arc<TsConfig>>, ResolveError>,
) -> bool {
    match found {
        Ok(Some(config)) => is_editor_only_jsconfig(ctx, config.path()),
        Err(ResolveError::TsconfigLoadFailed { path, .. }) => is_editor_only_jsconfig(ctx, path),
        _ => false,
    }
}

/// Record each diagnostic on `config` in `ctx.tsconfig_errors`. Returns `true`
/// when at least one diagnostic was present.
fn record_tsconfig_diagnostics(ctx: &ResolveContext<'_>, config: &TsConfig) -> bool {
    let diagnostics = config.diagnostics();
    if diagnostics.is_empty() {
        return false;
    }
    for diagnostic in diagnostics {
        note_tsconfig_error(ctx, &diagnostic.error);
    }
    true
}

/// The cause of a config load error, which [`is_tsconfig_error`] accepts. The
/// caller then retries without the config.
fn load_error_source(err: ResolveError) -> ResolveError {
    match err {
        ResolveError::TsconfigLoadFailed { source, .. } => *source,
        other => other,
    }
}

/// Keep the tsconfig error for the caller of the resolver, which logs it.
fn note_tsconfig_error(ctx: &ResolveContext<'_>, err: &ResolveError) {
    if let Ok(mut seen) = ctx.tsconfig_errors.lock() {
        seen.insert(err.to_string());
    }
}

/// Resolve a specifier again without Metro platform extensions when the
/// platform-extension resolution returned the importing file itself.
///
/// `UserMenu.ios.tsx` often re-exports the types of `UserMenu.tsx` with
/// `export type { Props } from "./UserMenu"`. Metro platform extensions turn
/// `./UserMenu` into `UserMenu.ios.tsx`, which is a self-import that the
/// author did not intend. TypeScript without `moduleSuffixes` resolves the
/// specifier to the base file, so the retry does the same. When no base
/// module exists, the original resolution stays.
pub(super) fn skip_platform_self_resolution(
    ctx: &ResolveContext<'_>,
    from_file: &Path,
    specifier: &str,
    resolution: Resolution,
    used_tsconfig_fallback: bool,
) -> Resolution {
    if !may_be_platform_self_resolution(from_file, specifier, resolution.path())
        || !same_path(ctx.canonicalize_cache, from_file, resolution.path())
    {
        return resolution;
    }
    let resolver = ctx
        .script_resolver
        .clone_with_options(without_platform_extensions(
            ctx.script_resolver.options().clone(),
        ));
    super::work::note_oxc_resolve(specifier);
    let retry = if used_tsconfig_fallback {
        resolver.resolve(from_file.parent().unwrap_or(from_file), specifier)
    } else {
        resolve_file_in_root(ctx, &resolver, from_file, specifier)
    };
    retry.unwrap_or(resolution)
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use rustc_hash::{FxHashMap, FxHashSet};

    use super::*;
    use crate::read_trace::{TsconfigReadLog, resolver_for_root};
    use crate::resolve::package_manifests::PackageManifests;
    use crate::resolve::specifier::build_resolve_options;
    use crate::resolve::style_context::StyleResolvers;
    use crate::resolve::types::{CanonicalizeCache, TsconfigCache};

    fn run_attempt(files: &[(&str, &str)], from: &str, specifier: &str) -> (bool, Vec<String>) {
        run_attempt_below("", files, from, specifier)
    }

    /// Resolve with the analysed root at `root_dir` below the written files.
    fn run_attempt_below(
        root_dir: &str,
        files: &[(&str, &str)],
        from: &str,
        specifier: &str,
    ) -> (bool, Vec<String>) {
        let temp = tempfile::tempdir().expect("tempdir");
        let base = dunce::canonicalize(temp.path()).expect("canonical base");
        for (rel, content) in files {
            let path = base.join(rel);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
            std::fs::write(path, content).expect("write");
        }
        let root = if root_dir.is_empty() {
            base.clone()
        } else {
            base.join(root_dir)
        };
        let options = build_resolve_options(&root, &[], &[]);
        let resolver = resolver_for_root(&root, options, TsconfigReadLog::default());
        let style_resolvers = StyleResolvers::new(&[], &[]);
        let stylesheet_ids = crate::resolve::style_context::StylesheetIds::default();
        let path_to_id = FxHashMap::default();
        let raw_path_to_id = FxHashMap::default();
        let workspace_roots = FxHashMap::default();
        let package_manifests = PackageManifests::default();
        let tsconfig_errors = Mutex::new(FxHashSet::default());
        let tsconfig_cache = TsconfigCache::default();
        let canonicalize_cache = CanonicalizeCache::default();

        let ctx = ResolveContext {
            resolver: &resolver,
            script_resolver: &resolver,
            style_resolvers: &style_resolvers,
            stylesheet_ids: &stylesheet_ids,
            extensions: &[],
            path_to_id: &path_to_id,
            raw_path_to_id: &raw_path_to_id,
            workspace_roots: &workspace_roots,
            package_manifests: &package_manifests,
            has_deno_import_maps: false,
            condition_names: &[],
            path_aliases: &[],
            scoped_path_aliases: &crate::resolve::scoped_aliases::ScopedAliases::default(),
            scss_include_paths: &[],
            style_load_paths: &[],
            static_dir_mappings: &[],
            framework_static_dir_mappings: &[],
            root: &root,
            canonical_fallback: None,
            tsconfig_errors: &tsconfig_errors,
            tsconfig_cache: &tsconfig_cache,
            canonicalize_cache: &canonicalize_cache,
        };

        let attempt = resolve_file_with_resolver_and_tsconfig_fallback(
            &ctx,
            &resolver,
            &base.join(from),
            specifier,
        );
        let used_fallback = match attempt {
            ResolveFileAttempt::Resolved {
                used_tsconfig_fallback,
                ..
            }
            | ResolveFileAttempt::Failed {
                used_tsconfig_fallback,
            } => used_tsconfig_fallback,
        };
        let mut errors: Vec<String> = tsconfig_errors
            .into_inner()
            .expect("lock")
            .into_iter()
            .collect();
        errors.sort();
        (used_fallback, errors)
    }

    #[test]
    #[cfg_attr(miri, ignore = "creates temp dirs via filesystem")]
    fn missing_tsconfig_extends_records_diagnostic_and_uses_fallback() {
        let (used_fallback, errors) = run_attempt(
            &[
                ("tsconfig.json", r#"{ "extends": "./missing-base.json" }"#),
                ("src/index.ts", "import './helper';\n"),
                ("src/helper.ts", "export const x = 1;\n"),
            ],
            "src/index.ts",
            "./helper",
        );
        assert!(used_fallback);
        assert!(
            !errors.is_empty(),
            "missing extends must record a tsconfig diagnostic"
        );
    }

    #[test]
    #[cfg_attr(miri, ignore = "creates temp dirs via filesystem")]
    fn circular_tsconfig_extends_records_diagnostic_and_uses_fallback() {
        let (used_fallback, errors) = run_attempt(
            &[
                ("tsconfig.json", r#"{ "extends": "./tsconfig.a.json" }"#),
                ("tsconfig.a.json", r#"{ "extends": "./tsconfig.json" }"#),
                ("src/index.ts", "import './helper';\n"),
                ("src/helper.ts", "export const x = 1;\n"),
            ],
            "src/index.ts",
            "./helper",
        );
        assert!(used_fallback);
        assert!(
            !errors.is_empty(),
            "circular extends must record a tsconfig diagnostic"
        );
    }

    #[test]
    #[cfg_attr(miri, ignore = "creates temp dirs via filesystem")]
    fn malformed_tsconfig_above_the_root_records_the_error_and_uses_fallback() {
        let (used_fallback, errors) = run_attempt_below(
            "pkg",
            &[
                ("tsconfig.json", "{ broken"),
                ("pkg/package.json", r#"{ "name": "pkg" }"#),
                ("pkg/src/index.ts", "import './helper';\n"),
                ("pkg/src/helper.ts", "export const x = 1;\n"),
            ],
            "pkg/src/index.ts",
            "./helper",
        );
        assert!(used_fallback);
        assert_eq!(errors.len(), 1, "{errors:?}");
    }
}
