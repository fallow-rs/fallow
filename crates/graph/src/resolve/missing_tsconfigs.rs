//! The missing `extends` targets that no other record of the graph cache holds.
//!
//! The `main` field of an installed package can name a config that does not
//! exist. [`crate::missed_probes`] drops each missed path inside a package,
//! because an install marker covers the package. A build step or a manual edit
//! can create the file without a change to a marker.
//!
//! The error of the resolver gives only the `extends` specifier. So this
//! module records the package directory in the log of the tsconfig reads. The
//! cache key does not cover a directory, and the run stores no graph.
//!
//! Only the lookup directories of the configs that extend the missing target
//! count. Another workspace can have the same package installed, and its copy
//! cannot supply the target.
//!
//! The other missing targets need no record here:
//!
//! - The cache key lists each file that a relative `extends` names, so a new
//!   file changes the key.
//! - The missed probes hold the directory of a package that is not installed.

use std::path::{Path, PathBuf};

use oxc_resolver::ResolveOptions;
use rustc_hash::FxHashSet;

use super::path_info::extract_package_name;
use super::specifier::build_resolve_options;
use super::types::TsconfigError;
use crate::read_trace::{Resolver, TsconfigReadLog, resolver_for_root};

/// Add the missing targets of `errors` to `reads`. `root` is the project root.
pub(super) fn note(root: &Path, errors: &FxHashSet<TsconfigError>, reads: &TsconfigReadLog) {
    let mut missing: FxHashSet<String> = FxHashSet::default();
    for target in errors.iter().filter_map(|error| error.not_found.as_deref()) {
        if target.is_absolute() {
            continue;
        }
        let specifier = target.to_string_lossy();
        if specifier.starts_with('#') {
            // The `imports` field can map the specifier to any package.
            reads.note(target);
        } else {
            missing.insert(specifier.into_owned());
        }
    }
    if missing.is_empty() {
        return;
    }
    let resolver = extends_resolver(root);
    let configs = reads.paths();
    for specifier in &missing {
        let package = extract_package_name(specifier);
        let failing: Vec<&Path> = configs
            .iter()
            .map(PathBuf::as_path)
            .filter(|config| misses(&resolver, config, specifier))
            .collect();
        for dir in lookup_dirs(&failing) {
            let package_dir = dir.join("node_modules").join(&package);
            if package_dir.is_dir() {
                reads.note(&package_dir);
            }
        }
    }
}

/// A resolver that loads one config and its `extends` chain.
///
/// It does not load `references`, because an error of a referenced project is
/// not an error of the config. It has its own cache, because the project
/// resolvers must not reuse a config without its references.
fn extends_resolver(root: &Path) -> Resolver {
    let options = ResolveOptions {
        tsconfig: None,
        ..build_resolve_options(root, &[], &[])
    };
    resolver_for_root(root, options, TsconfigReadLog::default())
}

/// True when `config` extends `specifier` and does not load because of it. A
/// config that this crate cannot parse counts as one that extends `specifier`.
fn misses(resolver: &Resolver, config: &Path, specifier: &str) -> bool {
    let extends = fallow_config::tsconfig_extends_specifiers(config);
    if extends.is_some_and(|names| !names.iter().any(|name| name == specifier)) {
        return false;
    }
    resolver.resolve_tsconfig(config).is_err()
}

/// Each directory where the resolver looks for a `node_modules` directory for
/// one of `configs`. The resolver starts at the real path of a config.
fn lookup_dirs(configs: &[&Path]) -> FxHashSet<PathBuf> {
    let mut dirs = FxHashSet::default();
    for config in configs {
        let real = dunce::canonicalize(config).ok();
        for start in [Some(*config), real.as_deref()]
            .into_iter()
            .flatten()
            .filter_map(Path::parent)
        {
            for dir in fallow_io::audit_snapshot::lookup_ancestors(start) {
                if !dirs.insert(dir.to_path_buf()) {
                    break;
                }
            }
        }
    }
    dirs
}
