//! The lookups of the `extends` packages that no other record of the graph
//! cache holds.
//!
//! An `extends` of a package can depend on a path that does not exist: the
//! package is not installed, or the `main` field of its manifest names a
//! config that a build step creates later. [`crate::missed_probes`] drops each
//! missed path inside an install, because an install marker covers the
//! packages. A build step or a manual edit changes no marker.
//!
//! So this module does the lookup of each such `extends` again, and keeps
//! everything that the lookup learns:
//!
//! - Each missed path becomes a missed probe. A warm run refuses the graph
//!   cache when one of them exists.
//! - Each manifest that the lookup read goes to the log of the tsconfig reads.
//!   Its fields select the config. When the cache key does not cover the
//!   manifest, the run stores no graph.
//!
//! The real path behind each config that the resolver read counts too, because
//! the aliases of a config start there.
//!
//! The lookup starts from the config that names the package: a copy that
//! another workspace has installed cannot supply the target.
//!
//! A missing file of a relative `extends` needs no record. The cache key lists
//! each file that a relative `extends` names, so a new file changes the key.

use std::path::Path;

use oxc_resolver::{ExtendsField, ResolveOptions, TsConfig};

use super::specifier::build_resolve_options;
use crate::crossed_paths::Found;
use crate::missed_probes::{MissRecorder, note_found};
use crate::read_trace::{Resolver, TsconfigReadLog, extends_resolver_for_root};

/// Record the package lookups of each config in `reads`. `root` is the project
/// root.
pub(super) fn note(root: &Path, reads: &TsconfigReadLog, probes: &MissRecorder) {
    if !probes.is_recording() {
        return;
    }
    let packages = ExtendsLookup::new(root);
    let imports = ExtendsLookup::new(root);
    for config in reads.paths() {
        // A link behind a config can get another target with equal files.
        probes.in_installed_scope(|| note_found(&config, Found::Unknown));
        let Some(dir) = config.parent() else {
            continue;
        };
        for specifier in package_specifiers(&config) {
            // `resolve` splits a query and a fragment from the specifier. The
            // lookup of an `extends` does not, so the two can differ.
            if specifier.chars().skip(1).any(|c| matches!(c, '?' | '#')) {
                reads.note(&dir.join(&specifier));
                continue;
            }
            let is_import = specifier.starts_with('#');
            let lookup = if is_import { &imports } else { &packages };
            let resolved = probes.in_installed_scope(|| lookup.resolver.resolve(dir, &specifier));
            // After a match, `resolve` also reads each manifest between the
            // target and the root of its package. The lookup of an `extends`
            // does not. Below a package root, it reads only the manifest of a
            // subpath, which the cache key lists. An entry of the `imports`
            // field can name another package, so all of its manifests count.
            let package_root = resolved
                .as_ref()
                .ok()
                .and_then(|resolution| resolution.package_json()?.path().parent())
                .filter(|_| !is_import);
            for manifest in lookup.manifests.take() {
                let is_extra = package_root.is_some_and(|package_root| {
                    manifest
                        .parent()
                        .is_some_and(|dir| dir != package_root && dir.starts_with(package_root))
                });
                if !is_extra {
                    reads.note(&manifest);
                }
            }
        }
    }
}

/// A resolver for `extends`, and the manifests that it read.
struct ExtendsLookup {
    resolver: Resolver,
    manifests: TsconfigReadLog,
}

impl ExtendsLookup {
    fn new(root: &Path) -> Self {
        let manifests = TsconfigReadLog::default();
        Self {
            resolver: extends_resolver(root, &manifests),
            manifests,
        }
    }
}

/// The `extends` specifiers of `config` that `oxc_resolver` resolves as a
/// package or as an entry of the `imports` field.
///
/// This uses the parser of `oxc_resolver`. A file that this parser rejects has
/// no `extends` lookup.
fn package_specifiers(config: &Path) -> Vec<String> {
    let Ok(json) = std::fs::read_to_string(config) else {
        return Vec::new();
    };
    let Ok(parsed) = TsConfig::parse(false, config, config, json) else {
        return Vec::new();
    };
    let specifiers = match parsed.extends {
        Some(ExtendsField::Single(specifier)) => vec![specifier],
        Some(ExtendsField::Multiple(specifiers)) => specifiers,
        None => Vec::new(),
    };
    specifiers
        .into_iter()
        .filter(|specifier| !specifier.is_empty() && !specifier.starts_with(['.', '/']))
        .collect()
}

/// The resolver that `oxc_resolver` uses for the `extends` of a tsconfig.
///
/// It has its own cache, because a lookup that another resolver did before
/// makes no file system call and gives no record.
fn extends_resolver(root: &Path, manifests: &TsconfigReadLog) -> Resolver {
    let project = build_resolve_options(root, &[], &[]);
    let options = ResolveOptions {
        tsconfig: None,
        condition_names: vec!["node".into(), "import".into()],
        extensions: vec![".json".into()],
        main_files: vec!["tsconfig".into()],
        yarn_pnp: project.yarn_pnp,
        cwd: project.cwd,
        ..ResolveOptions::default()
    };
    extends_resolver_for_root(root, options, manifests.clone())
}
