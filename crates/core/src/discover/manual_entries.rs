//! Manual entries and project tooling loaded outside the runtime graph.

use fallow_config::ResolvedConfig;
use fallow_types::discover::{DiscoveredFile, EntryPoint, EntryPointSource};

use super::EntryPointDiscovery;

/// Push entries for files matching the user-configured manual entry glob patterns.
#[expect(
    clippy::expect_used,
    reason = "entry glob patterns are validated before entry point discovery"
)]
pub(super) fn push_manual_entry_matches(
    entries: &mut Vec<EntryPoint>,
    config: &ResolvedConfig,
    relative_paths: &[String],
    files: &[DiscoveredFile],
) {
    let mut builder = globset::GlobSetBuilder::new();
    for pattern in &config.entry_patterns {
        builder.add(
            fallow_config::compile_path_glob(pattern)
                .expect("entry pattern was validated at config load time"),
        );
    }
    let Ok(glob_set) = builder.build() else {
        return;
    };
    if glob_set.is_empty() {
        return;
    }
    for (idx, rel) in relative_paths.iter().enumerate() {
        if glob_set.is_match(rel) {
            entries.push(EntryPoint {
                path: files[idx].path.clone(),
                source: EntryPointSource::ManualEntry,
            });
        }
    }
}

/// Minimum `__metadata.version` written by Yarn 4 in `yarn.lock`.
/// Yarn 3.8.0 writes `6`; Yarn 4.0.0 writes `8`; Yarn 4.17.1 writes `10`.
const YARN_V4_LOCKFILE_METADATA_VERSION: u64 = 8;

fn push_yarn_constraints(
    discovery: &mut EntryPointDiscovery,
    config: &ResolvedConfig,
    root_pkg: Option<&fallow_config::PackageJson>,
    relative_paths: &[String],
    files: &[DiscoveredFile],
) {
    // Yarn loads constraints from the project root. As a support entry the
    // config reaches its helpers without displacing the default runtime index.
    let Some(index) = relative_paths
        .iter()
        .position(|path| path == "yarn.config.cjs")
    else {
        return;
    };
    let is_yarn_v4 = match root_pkg.and_then(|pkg| pkg.package_manager.as_deref()) {
        Some(manager) => manager
            .strip_prefix("yarn@")
            .and_then(|version| version.split('.').next())
            .and_then(|major| major.parse::<u64>().ok())
            .is_some_and(|major| major >= 4),
        None => fallow_config::PackageManager::yarn_lockfile_metadata_version(&config.root)
            .is_some_and(|version| version >= YARN_V4_LOCKFILE_METADATA_VERSION),
    };
    if !is_yarn_v4 {
        return;
    }
    let path = files[index].path.clone();
    if config.production() {
        discovery.production_excluded.push(path);
    } else {
        discovery.support_entries.push(EntryPoint {
            path,
            source: EntryPointSource::InfrastructureConfig,
        });
    }
}

/// Push the files that a `supportEntry` glob matches: support entry points in
/// default mode, and files that take no part in the analysis in production
/// mode. A file that another entry source also seeds stays an entry point,
/// because the dedup of the categorized entry points drops it from the
/// excluded set.
#[expect(
    clippy::expect_used,
    reason = "supportEntry glob patterns are validated before entry point discovery"
)]
pub(super) fn push_support_entry_matches(
    discovery: &mut EntryPointDiscovery,
    config: &ResolvedConfig,
    root_pkg: Option<&fallow_config::PackageJson>,
    relative_paths: &[String],
    files: &[DiscoveredFile],
) {
    push_yarn_constraints(discovery, config, root_pkg, relative_paths, files);

    if let Some(code) = &config.code {
        for input in &code.inputs.modules {
            if input.path == code.config_path {
                continue;
            }
            let Some(file) = files.iter().find(|f| f.path == input.path) else {
                continue;
            };
            if config.production() {
                discovery.production_excluded.push(file.path.clone());
            } else {
                discovery.support_entries.push(EntryPoint {
                    path: file.path.clone(),
                    source: EntryPointSource::ManualEntry,
                });
            }
        }
    }
    if config.support_entry_patterns.is_empty() {
        return;
    }
    let mut builder = globset::GlobSetBuilder::new();
    for pattern in &config.support_entry_patterns {
        builder.add(
            fallow_config::compile_path_glob(pattern)
                .expect("supportEntry pattern was validated at config load time"),
        );
    }
    let Ok(glob_set) = builder.build() else {
        return;
    };
    for (idx, rel) in relative_paths.iter().enumerate() {
        if !glob_set.is_match(rel) {
            continue;
        }
        let path = files[idx].path.clone();
        if config.production() {
            discovery.production_excluded.push(path);
        } else {
            discovery.support_entries.push(EntryPoint {
                path,
                source: EntryPointSource::ManualEntry,
            });
        }
    }
}
