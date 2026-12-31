//! Configuration loading and resolution for fallow.
//!
//! Owns the user-facing config model ([`FallowConfig`] and its sections),
//! config-file discovery and `extends` inheritance, validation of
//! user-supplied globs and patterns, and resolution into the pre-compiled
//! [`ResolvedConfig`] the analysis crates consume. Also hosts workspace and
//! `package.json` discovery, declarative external plugin definitions, rule
//! packs, and the in-place config editing used by `fallow fix`.
//!
//! Config section structs such as [`RulesConfig`] are not `#[non_exhaustive]`
//! and gain new public fields in minor releases as rules are added, so
//! exhaustive struct literals in downstream code are source-breaking on
//! upgrade. Construct them with struct update syntax, for example
//! `RulesConfig { unused_files: Severity::Off, ..RulesConfig::default() }`,
//! to stay source-compatible.
//!
//! User documentation for the configuration file is on [fallow.tools](https://fallow.tools/docs/configuration/overview/):
//!
//! - [Configuration overview](https://fallow.tools/docs/configuration/overview/)
//! - [Rules](https://fallow.tools/docs/configuration/rules/)
//! - [Workspaces](https://fallow.tools/docs/configuration/workspaces/)
//! - [Boundaries](https://fallow.tools/docs/configuration/boundaries/)

#![warn(missing_docs)]
#![cfg_attr(not(test), deny(clippy::disallowed_methods))]
#![cfg_attr(
    test,
    allow(
        clippy::unwrap_used,
        clippy::expect_used,
        reason = "tests use unwrap and expect to keep fixture setup concise"
    )
)]

mod config;
mod config_inputs;
mod config_value_writer;
mod config_writer;
mod declared_package_manager;
mod external_plugin;
/// Extglob groups, such as `!(*.spec)`, rewritten for `globset`.
pub mod extglob;
mod fixability;
mod ignore_files;
mod install_references;
/// JSONC parsing helpers pinning the dialect fallow accepts.
pub mod jsonc;
pub mod levenshtein;
mod manifest_pass;
mod markdown;
pub use markdown::{MarkdownRule, MarkdownSources};
mod package_manager;
mod parse_error;
#[doc(hidden)]
pub mod permutation;
/// Edit plans for the catalogs of `pnpm-workspace.yaml`.
pub mod pnpm_catalog_edit;
mod production_env;
mod project_read;
pub use project_read::{
    clear_project_scope_bases, dir_inside_scope_base, may_probe_project_path, project_checkout_top,
    project_scope_base, scope_generation,
};
mod rule_pack;
mod schemas;
pub use fallow_io::global_store::links_dir as global_store_links_dir;
pub use fallow_io::snapshot_checkout::{
    SnapshotCheckout, SnapshotLink, forget_snapshot_checkout, register_snapshot_checkout,
    snapshot_checkout,
};
mod run_inputs;
mod source_walk;
pub mod toml_input;
mod workspace;
mod workspace_owners;
/// YAML parsing behind one internal API.
pub mod yaml;

pub use config::*;
pub use config_inputs::*;
pub use config_value_writer::*;
pub use config_writer::*;
pub use declared_package_manager::{
    DeclaredPackageManager, DeclaredVersion, PackageJsonOverrideReads, PnpmOverrideSyntax,
    declared_pnpm_major, pnpm_workspace_overrides_ignored,
};
pub use external_plugin::*;
pub use fixability::*;
pub use ignore_files::{
    IgnoreFileSources, WalkKind, checked_global_gitignore, checked_walk_builder,
    readable_ignore_file,
};
pub use install_references::{InstallReferences, PatchedDependency};
pub use manifest_pass::{
    ManifestReadPass, begin_analysis_canonical_dirs, begin_manifest_read_pass,
    begin_snapshot_manifest_read_pass, is_snapshot_active as is_snapshot_manifest_read_pass_active,
};
pub use package_manager::PackageManager;
#[doc(hidden)]
pub use permutation::{PermutationSite, sort_permuted};
pub use production_env::*;
pub use rule_pack::*;
pub use run_inputs::*;
pub use source_walk::{
    parallel_walk_builder, source_walk_builder, source_walked_workspaces,
    source_walked_workspaces_with_paths,
};
pub use workspace::*;
pub use workspace_owners::WorkspaceOwners;

use std::path::{Path, PathBuf};

/// Basename of the local walkthrough viewed-state ledger inside the cache dir.
const WALKTHROUGH_STATE_FILE: &str = "walkthrough-state.json";

/// Path to the local `fallow audit --walkthrough` viewed-state ledger inside a
/// resolved cache directory (default `<root>/.fallow`, already gitignored).
///
/// Pure path join, mirroring the `cache.bin` / `graph-cache.bin` / `churn.bin`
/// conventions; the file IO and serde live in the CLI crate to keep this crate
/// free of side effects.
#[must_use]
pub fn walkthrough_state_path(cache_dir: &Path) -> PathBuf {
    cache_dir.join(WALKTHROUGH_STATE_FILE)
}

#[cfg(test)]
mod walkthrough_state_path_tests {
    use super::walkthrough_state_path;
    use std::path::Path;

    #[test]
    fn joins_state_file_under_cache_dir() {
        let path = walkthrough_state_path(Path::new("/project/.fallow"));
        assert_eq!(path, Path::new("/project/.fallow/walkthrough-state.json"));
    }
}
