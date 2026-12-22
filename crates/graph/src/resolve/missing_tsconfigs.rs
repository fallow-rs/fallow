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
//! The other missing targets need no record here:
//!
//! - The cache key lists each file that a relative `extends` names, so a new
//!   file changes the key.
//! - The missed probes hold the directory of a package that is not installed.

use std::path::{Path, PathBuf};

use rustc_hash::FxHashSet;

use super::path_info::extract_package_name;
use super::types::TsconfigError;
use crate::read_trace::TsconfigReadLog;

/// Add the missing targets of `errors` to `reads`.
pub(super) fn note(errors: &FxHashSet<TsconfigError>, reads: &TsconfigReadLog) {
    let mut packages: FxHashSet<String> = FxHashSet::default();
    for target in errors.iter().filter_map(|error| error.not_found.as_deref()) {
        if target.is_absolute() {
            continue;
        }
        let specifier = target.to_string_lossy();
        if specifier.starts_with('#') {
            // The `imports` field can map the specifier to any package.
            reads.note(target);
        } else {
            packages.insert(extract_package_name(&specifier));
        }
    }
    if packages.is_empty() {
        return;
    }
    for dir in lookup_dirs(&reads.paths()) {
        let node_modules = dir.join("node_modules");
        for package in &packages {
            let package_dir = node_modules.join(package);
            if package_dir.is_dir() {
                reads.note(&package_dir);
            }
        }
    }
}

/// Each directory where the resolver looks for a `node_modules` directory for
/// one of `configs`. The resolver starts at the real path of a config.
fn lookup_dirs(configs: &[PathBuf]) -> FxHashSet<PathBuf> {
    let mut dirs = FxHashSet::default();
    for config in configs {
        let real = dunce::canonicalize(config).ok();
        for start in [Some(config.as_path()), real.as_deref()]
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
