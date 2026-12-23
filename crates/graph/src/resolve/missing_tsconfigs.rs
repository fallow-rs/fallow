//! The lookups of the `extends` packages that no other record of the graph
//! cache holds.
//!
//! An `extends` of a package can depend on a path that does not exist: the
//! package is not installed, or the `main` field of its manifest names a
//! config that a build step creates later. [`crate::missed_probes`] drops each
//! missed path inside an install, because an install marker covers the
//! packages. A build step or a manual edit changes no marker.
//!
//! So this module does the lookup of each such `extends` again and records
//! each missed path. A warm run refuses the graph cache when one of them
//! exists. The lookup starts only from the config that names the package: a
//! copy that another workspace has installed cannot supply the target.
//!
//! Two kinds of target have no path that this module can record. It then adds
//! a path to the log of the tsconfig reads. The cache key does not cover that
//! path, and the run stores no graph:
//!
//! - The `imports` field can map a missing `#` specifier to any package.
//! - The missed probes hold no path outside the project root. For a package
//!   there that has no such config, the log gets the package directory.
//!
//! A missing file of a relative `extends` needs no record. The cache key lists
//! each file that a relative `extends` names, so a new file changes the key.

use std::path::Path;

use oxc_resolver::ResolveOptions;
use rustc_hash::FxHashSet;

use super::path_info::extract_package_name;
use super::specifier::build_resolve_options;
use super::types::TsconfigError;
use crate::missed_probes::MissRecorder;
use crate::read_trace::{Resolver, TsconfigReadLog, resolver_for_root};

/// Record the package lookups of each config in `reads`, and add the targets
/// that have no such record to `reads`. `root` is the project root.
pub(super) fn note(
    root: &Path,
    errors: &FxHashSet<TsconfigError>,
    reads: &TsconfigReadLog,
    probes: &MissRecorder,
) {
    if !probes.is_recording() {
        return;
    }
    for target in errors.iter().filter_map(|error| error.not_found.as_deref()) {
        if target.to_string_lossy().starts_with('#') {
            reads.note(target);
        }
    }
    let resolver = extends_resolver(root);
    for config in reads.paths() {
        let Some(dir) = config.parent() else {
            continue;
        };
        for specifier in fallow_config::tsconfig_extends_packages(&config) {
            let found = probes.in_installed_scope(|| resolver.resolve(dir, &specifier).is_ok());
            if !found {
                note_outside_packages(root, dir, &specifier, reads);
            }
        }
    }
}

/// The resolver that `oxc_resolver` uses for the `extends` of a tsconfig.
///
/// It has its own cache, because a lookup that another resolver did before
/// makes no file system call and gives no record.
fn extends_resolver(root: &Path) -> Resolver {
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
    resolver_for_root(root, options, TsconfigReadLog::default())
}

/// Add each installed copy of the package of `specifier` that a lookup from
/// `dir` reaches outside `root`.
fn note_outside_packages(root: &Path, dir: &Path, specifier: &str, reads: &TsconfigReadLog) {
    let package = extract_package_name(specifier);
    let canonical_root = dunce::canonicalize(root).ok();
    for ancestor in fallow_io::audit_snapshot::lookup_ancestors(dir) {
        let is_inside = ancestor.starts_with(root)
            || canonical_root
                .as_deref()
                .is_some_and(|canonical| ancestor.starts_with(canonical));
        let package_dir = ancestor.join("node_modules").join(&package);
        if !is_inside && package_dir.is_dir() {
            reads.note(&package_dir);
        }
    }
}
