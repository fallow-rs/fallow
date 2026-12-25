//! One `oxc_resolver` file resolution with the fallbacks that keep it usable:
//! a retry without tsconfig after a tsconfig load error, and a retry without
//! Metro platform extensions after a platform self-resolution.

use std::path::Path;

use oxc_resolver::{Resolution, ResolveContext as OxcResolveContext, ResolveError};

use super::react_native::{may_be_platform_self_resolution, without_platform_extensions};
use super::specifier::same_path;
use super::style_context::{StyleLookup, is_style_file};
use super::tsconfig_scope::{ConfigOwner, config_owner};
use super::types::ResolveContext;
use crate::read_trace::Resolver;

/// Return `true` for errors raised while loading a tsconfig file (as opposed to
/// errors about the specifier itself). When `resolve_file` fails with one of these,
/// a broken sibling tsconfig is poisoning resolution for the current file, retrying
/// via `resolve(dir, specifier)` bypasses `TsconfigDiscovery::Auto` and restores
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
            ctx.resolver,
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
    match resolve_file_in_root(ctx, resolver, from_file, specifier) {
        Ok(resolution) => ResolveFileAttempt::Resolved {
            resolution,
            used_tsconfig_fallback: false,
        },
        Err(err) if is_tsconfig_error(&err) => {
            note_tsconfig_error(ctx, &err);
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
        Err(_) => ResolveFileAttempt::Failed {
            used_tsconfig_fallback: false,
        },
    }
}

/// Resolve `specifier` from `from_file` with the tsconfig discovery of
/// `oxc_resolver`, unless that discovery would go above the analysed root.
///
/// `TsconfigDiscovery::Auto` walks up until a tsconfig contains the file. A
/// project tsconfig that excludes the file does not stop the walk. A tsconfig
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
/// The discovery finds no `jsconfig.json`, so this function loads the one
/// that owns the file and gives it to the resolver.
pub(super) fn resolve_file_in_root(
    ctx: &ResolveContext<'_>,
    resolver: &Resolver,
    from_file: &Path,
    specifier: &str,
) -> Result<Resolution, ResolveError> {
    let dir = from_file.parent().unwrap_or(from_file);
    match config_owner(ctx, from_file) {
        ConfigOwner::Discovered => resolver.resolve_file(from_file, specifier),
        ConfigOwner::Unowned => resolver.resolve(dir, specifier),
        ConfigOwner::Jsconfig(path) => {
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
