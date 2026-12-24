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
//! - Each manifest that the lookup read counts with a hash of its content,
//!   because its fields select the config.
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
use crate::missed_probes::{MissRecorder, is_below_node_modules, note_found};
use crate::read_trace::{Resolver, TsconfigReadLog, resolver_for_root};

/// Record the package lookups of each config in `reads`. `root` is the project
/// root.
pub(super) fn note(root: &Path, reads: &TsconfigReadLog, probes: &MissRecorder) {
    if !probes.is_recording() {
        return;
    }
    let resolver = extends_resolver(root);
    for config in reads.paths() {
        // A link in the place of a config, or of a directory above it, can lead
        // to an equal config in another directory.
        probes.in_installed_scope(|| {
            for path in config
                .ancestors()
                .take_while(|path| is_below_node_modules(path))
            {
                note_found(path, Found::Unknown);
            }
        });
        let Some(dir) = config.parent() else {
            continue;
        };
        for specifier in package_specifiers(&config) {
            if !can_repeat(&specifier) {
                reads.note(&dir.join(&specifier));
                continue;
            }
            probes.in_installed_scope(|| {
                let _ = resolver.resolve(dir, &specifier);
            });
        }
    }
}

/// True when `resolve` does the same lookup for `specifier` as an `extends`.
///
/// `resolve` splits a query and a fragment from the specifier, and an `extends`
/// does not. An `extends` of `.base` names the path `.base.json`.
fn can_repeat(specifier: &str) -> bool {
    let name = specifier.strip_prefix('#').unwrap_or(specifier);
    !name.starts_with('.') && !name.contains(['?', '#'])
}

/// The `extends` specifiers of `config` that need a second lookup: each one
/// that is not an absolute path or a plain relative path.
///
/// This uses the parser of `oxc_resolver`. A file that this parser rejects has
/// no `extends` lookup.
fn package_specifiers(config: &Path) -> Vec<String> {
    let Ok(json) = fallow_io::read_guard::read_regular_text(config) else {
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
        .filter(|specifier| {
            !matches!(specifier.as_str(), "" | "." | "..")
                && !["/", "./", "../"]
                    .iter()
                    .any(|prefix| specifier.starts_with(prefix))
        })
        .collect()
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
