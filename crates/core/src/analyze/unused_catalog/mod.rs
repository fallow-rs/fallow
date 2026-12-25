//! Detection of unused package manager catalog entries and unresolved references
//! in workspace `package.json` files.
//!
//! pnpm 9+ supports two catalog forms in `pnpm-workspace.yaml`:
//! - the top-level `catalog:` map ("default" catalog)
//! - the top-level `catalogs:` map of named catalogs
//!
//! Bun supports matching catalog forms in root `package.json`, either under
//! `workspaces.catalog` / `workspaces.catalogs` or top-level `catalog` /
//! `catalogs`.
//!
//! Workspace packages reference catalog versions from their `dependencies` /
//! `devDependencies` / `peerDependencies` / `optionalDependencies` via the
//! `catalog:` protocol (`"react": "catalog:"`, `"old-react": "catalog:react17"`).
//! pnpm also resolves the protocol in override values: the `overrides` section
//! of `pnpm-workspace.yaml`, and `pnpm.overrides` and `resolutions` in the
//! root `package.json` up to pnpm 10. When these `package.json` sources are
//! not empty, pnpm 10 and earlier ignore the `pnpm-workspace.yaml` overrides.
//! pnpm before 10.5.1 does not read the `pnpm-workspace.yaml` overrides at
//! all. The `packageManager` field selects the sources; see
//! `package_manager::PackageJsonOverrideReads` and
//! `package_manager::pnpm_workspace_overrides_ignored`. These override
//! values are catalog consumers too, keyed by the override target package.
//!
//! Two findings are emitted:
//!
//! 1. **`unused-catalog-entries`**: a catalog entry no workspace `package.json`
//!    references via the `catalog:` protocol. Also tracks `hardcoded_consumers`:
//!    workspace packages declaring the same package with a non-`catalog:`
//!    version range. Helps users decide whether to delete the catalog entry or
//!    switch the consumers to `catalog:`.
//!
//! 2. **`unresolved-catalog-references`**: the inverse. A `package.json`
//!    references a `catalog:` or `catalog:<name>` that does not declare the
//!    consumed package. `pnpm install` errors with
//!    the package manager install; fallow surfaces this statically before any
//!    install runs. Each finding carries
//!    `available_in_catalogs`: other catalogs in the same workspace that DO
//!    declare the package, so consumers can flip the reference instead of
//!    adding a new catalog entry. Suppression: `ignoreCatalogReferences`
//!    config rules (per-package, optionally scoped by catalog name and/or
//!    consumer glob).
//!
//! The default catalog can be referenced as either `catalog:` (bare) or
//! `catalog:default`; both forms are treated as identical per the pnpm spec.
//!
//! pnpm applies an override before it resolves a `catalog:` reference. A
//! `package.json` reference to a package that a plain override key (`vite`,
//! no version selector) or a `<consumer>>vite` key overrides is therefore not
//! unresolved. pnpm 11 fails the install for a key with a version selector
//! (`vite@^5`), so such a key does not suppress the finding.
//!
//! A workspace with its own `pnpm-workspace.yaml` that no root workspace
//! pattern declares is an independent project. pnpm resolves the references
//! of the project and of its members against the catalog of that file, so
//! these manifests are not consumers of the root catalog. Each independent
//! project gets its own catalog state, and its findings name its own
//! `pnpm-workspace.yaml`. A workspace that a root manifest pattern declares
//! belongs to the root project, also when it sits below a nested
//! `pnpm-workspace.yaml`, because pnpm runs from the root for that member.
//!
//! A workspace pattern whose directory does not exist hides packages that
//! can consume catalog entries. A missing directory of a root pattern skips
//! the unused-entry check of every catalog. A missing directory of a
//! `packages` entry of a nested `pnpm-workspace.yaml` skips the check of
//! that catalog only.

use std::convert::Infallible;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};

#[cfg(test)]
use fallow_config::parse_pnpm_catalog_data;
use fallow_config::{
    CompiledIgnoreCatalogReferenceRule, KeyLocation, ManifestPatternMatcher,
    OverrideDependencyGroup, PackageJson, PnpmCatalogData, PnpmOverrideData, ResolvedConfig,
    WorkspaceDiagnostic, WorkspaceDiagnosticKind, WorkspaceInfo, is_independent_pnpm_project,
    nested_member_dirs_missing, parse_bun_package_json_resolutions, parse_override_key,
    parse_package_json_catalog_data, parse_pnpm_catalog_data_with_includes,
    parse_pnpm_package_json_overrides, parse_pnpm_workspace_overrides,
    record_workspace_diagnostics,
};
use fallow_types::results::{EmptyCatalogGroup, UnresolvedCatalogReference, UnusedCatalogEntry};
use rustc_hash::{FxHashMap, FxHashSet};

use super::package_json_utils::{
    DEPENDENCIES, DEV_DEPENDENCIES, OPTIONAL_DEPENDENCIES, PEER_DEPENDENCIES, visit_section_keys,
};
use super::package_manager::{
    DeclaredPackageManager, PackageJsonOverrideReads, PnpmOverrideSyntax, declared_pnpm_major,
    pnpm_workspace_overrides_ignored,
};

mod suppressions;

use crate::discover::project_read::read_project_file;
use suppressions::suppressed_yaml_catalog_entries_for_source;

const PNPM_WORKSPACE_FILE: &str = "pnpm-workspace.yaml";
const PACKAGE_JSON_FILE: &str = "package.json";

/// Catalog analysis state: parsed catalog data and walked consumer references.
/// Built once per analysis run so both detectors share parsing cost.
pub struct PnpmCatalogState {
    data: PnpmCatalogData,
    consumers: CatalogConsumers,
    source_path: PathBuf,
    included_sources: Vec<PathBuf>,
    /// True when `source_path` resolves to the same canonical file as an
    /// `include:` delegate of another pnpm project in the repository.
    source_is_delegated: bool,
    catalog_suppressions: FxHashMap<PathBuf, suppressions::CatalogSuppressions>,
    /// Whether this run sees every package that can consume the catalog, so
    /// that an entry with no consumer is proven unused.
    can_prove_unused: bool,
}

impl PnpmCatalogState {
    fn entry_source_path(&self, delegated_source: Option<&Path>) -> PathBuf {
        match delegated_source {
            Some(rel) => match self.source_path.parent() {
                Some(parent) if !parent.as_os_str().is_empty() => parent.join(rel),
                _ => rel.to_path_buf(),
            },
            None => self.source_path.clone(),
        }
    }

    pub(super) fn unknown_targets(
        &self,
        root: &Path,
    ) -> impl Iterator<Item = fallow_types::results::StaleSuppression> {
        let mut paths: Vec<&PathBuf> = self.catalog_suppressions.keys().collect();
        paths.sort();
        paths.into_iter().flat_map(move |source_path| {
            let path = root.join(source_path);
            self.catalog_suppressions[source_path]
                .unknown
                .iter()
                .map(move |target| crate::suppress::unknown_kind_stale_entry(&path, target))
        })
    }
}

/// Build one catalog analysis state for the project root and one for each
/// independent pnpm project below it.
///
/// A workspace that a root manifest pattern declares belongs to the project
/// root. Any other workspace belongs to the nearest independent pnpm project
/// that contains it, or else to the project root. pnpm resolves the `catalog:` references
/// of a workspace against the catalog of the `pnpm-workspace.yaml` of that
/// project, so each state reads one catalog and the manifests that belong to
/// it.
///
/// A state is left out when its `pnpm-workspace.yaml` does not parse. The
/// root state is also left out when the root has no `pnpm-workspace.yaml`
/// and its `package.json` declares no Bun catalog.
pub fn gather_pnpm_catalog_states(
    config: &ResolvedConfig,
    workspaces: &[WorkspaceInfo],
) -> Vec<PnpmCatalogState> {
    let mut owners = ProjectOwners::new(&config.root);
    let root_declared = ManifestPatternMatcher::load(&config.root);
    let mut root_members = Vec::new();
    let mut nested_members: std::collections::BTreeMap<PathBuf, Vec<&WorkspaceInfo>> =
        std::collections::BTreeMap::new();
    for ws in workspaces {
        let owner = if root_declared.declares(&config.root, &ws.root) {
            None
        } else {
            owners.owner_of(&ws.root)
        };
        match owner {
            Some(project) => nested_members.entry(project).or_default().push(ws),
            None => root_members.push(ws),
        }
    }

    let root_can_prove_unused = can_prove_unused_catalog_entries(config);
    let mut states = Vec::with_capacity(nested_members.len() + 1);
    states.extend(gather_pnpm_catalog_state(
        config,
        &root_members,
        root_can_prove_unused,
    ));
    for (project, members) in nested_members {
        let can_prove_unused = root_can_prove_unused && !nested_member_dirs_missing(&project);
        states.extend(gather_nested_pnpm_catalog_state(
            config,
            &project,
            &members,
            can_prove_unused,
        ));
    }
    let delegated_canonical: FxHashSet<PathBuf> = states
        .iter()
        .flat_map(|state| state.included_sources.iter())
        .filter_map(|rel| dunce::canonicalize(config.root.join(rel)).ok())
        .collect();
    if !delegated_canonical.is_empty() {
        for state in &mut states {
            if dunce::canonicalize(config.root.join(&state.source_path))
                .is_ok_and(|canon| delegated_canonical.contains(&canon))
            {
                state.source_is_delegated = true;
            }
        }
    }
    states
}

/// The `pnpm-workspace.yaml` files whose catalogs an analysis of `config`
/// reads: the one of the project root and the one of each independent pnpm
/// project below it.
pub fn pnpm_catalog_files(config: &ResolvedConfig, workspaces: &[WorkspaceInfo]) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for state in gather_pnpm_catalog_states(config, workspaces) {
        let primary = config.root.join(&state.source_path);
        if primary
            .file_name()
            .is_some_and(|name| name == PNPM_WORKSPACE_FILE)
        {
            files.push(primary);
            for included in state.included_sources {
                files.push(config.root.join(included));
            }
        }
    }
    files
}

/// Finds the independent pnpm project that contains a workspace, with one
/// independence check per candidate directory.
struct ProjectOwners<'a> {
    root: &'a Path,
    independent: rustc_hash::FxHashMap<PathBuf, bool>,
}

impl<'a> ProjectOwners<'a> {
    fn new(root: &'a Path) -> Self {
        Self {
            root,
            independent: rustc_hash::FxHashMap::default(),
        }
    }

    /// The nearest directory at or above `ws_root`, and below the project
    /// root, that is an independent pnpm project.
    fn owner_of(&mut self, ws_root: &Path) -> Option<PathBuf> {
        let mut dir = ws_root;
        while dir != self.root && dir.starts_with(self.root) {
            if dir.join(PNPM_WORKSPACE_FILE).is_file() {
                let root = self.root;
                let independent = *self
                    .independent
                    .entry(dir.to_path_buf())
                    .or_insert_with(|| is_independent_pnpm_project(root, dir));
                if independent {
                    return Some(dir.to_path_buf());
                }
            }
            dir = dir.parent()?;
        }
        None
    }
}

fn collect_yaml_catalog_suppressions(
    source_path: &Path,
    yaml_source: &str,
    data: &PnpmCatalogData,
    included_files: &[(PathBuf, String)],
) -> (
    Vec<PathBuf>,
    FxHashMap<PathBuf, suppressions::CatalogSuppressions>,
) {
    let mut by_path = FxHashMap::default();
    let primary = suppressed_yaml_catalog_entries_for_source(yaml_source, data, None);
    if !primary.entries.is_empty() || !primary.unknown.is_empty() {
        by_path.insert(source_path.to_path_buf(), primary);
    }
    let parent = source_path.parent().filter(|p| !p.as_os_str().is_empty());
    let mut included_sources = Vec::with_capacity(included_files.len());
    for (rel_path, inc_source) in included_files {
        let project_rel = parent.map_or_else(|| rel_path.clone(), |dir| dir.join(rel_path));
        let supps =
            suppressed_yaml_catalog_entries_for_source(inc_source, data, Some(rel_path.as_path()));
        if !supps.entries.is_empty() || !supps.unknown.is_empty() {
            by_path.insert(project_rel.clone(), supps);
        }
        included_sources.push(project_rel);
    }
    (included_sources, by_path)
}

/// The catalog state of the independent pnpm project at `project`: its
/// `pnpm-workspace.yaml` catalog, its overrides, and the `package.json` of
/// each member. The findings name the files relative to the project root.
fn gather_nested_pnpm_catalog_state(
    config: &ResolvedConfig,
    project: &Path,
    members: &[&WorkspaceInfo],
    can_prove_unused: bool,
) -> Option<PnpmCatalogState> {
    let root = config.root.as_path();
    let yaml_path = project.join(PNPM_WORKSPACE_FILE);
    let yaml_source = read_project_file(root, &yaml_path)?;
    let loaded = match parse_pnpm_catalog_data_with_includes(project, &yaml_source) {
        Ok(loaded) => loaded,
        Err(error) => {
            report_malformed_pnpm_workspace_yaml(config, &yaml_path, error);
            return None;
        }
    };
    let source_path = yaml_path
        .strip_prefix(root)
        .map_or_else(|_| yaml_path.clone(), Path::to_path_buf);
    let (included_sources, catalog_suppressions) = collect_yaml_catalog_suppressions(
        &source_path,
        &yaml_source,
        &loaded.data,
        &loaded.included_files,
    );
    let mut consumer_pkg_paths: Vec<PathBuf> = members
        .iter()
        .map(|ws| ws.root.join(PACKAGE_JSON_FILE))
        .collect();
    let project_manifest = project.join(PACKAGE_JSON_FILE);
    if !consumer_pkg_paths.contains(&project_manifest) {
        consumer_pkg_paths.insert(0, project_manifest);
    }
    let mut consumers = collect_catalog_consumers(&consumer_pkg_paths, root);
    collect_pnpm_override_consumers(project, &mut consumers);
    Some(PnpmCatalogState {
        data: loaded.data,
        consumers,
        source_path,
        included_sources,
        source_is_delegated: false,
        catalog_suppressions,
        can_prove_unused,
    })
}

/// Read catalog declarations and walk workspace `package.json` files to build
/// the catalog analysis state of the project root. `workspaces` holds the
/// workspaces that belong to the root project. `pnpm-workspace.yaml` stays
/// the preferred source when present; otherwise Bun-style root `package.json`
/// catalogs are read from `workspaces.catalog` / `workspaces.catalogs`.
///
/// Returns `None` when `pnpm-workspace.yaml` does not parse. pnpm reads the
/// file with a more lenient parser, so its catalogs can still resolve; an
/// empty catalog would report every `catalog:` reference as unresolved.
fn gather_pnpm_catalog_state(
    config: &ResolvedConfig,
    workspaces: &[&WorkspaceInfo],
    can_prove_unused: bool,
) -> Option<PnpmCatalogState> {
    let yaml_path = config.root.join(PNPM_WORKSPACE_FILE);
    let (data, source_path, included_sources, catalog_suppressions) =
        if let Some(yaml_source) = read_project_file(&config.root, &yaml_path) {
            let loaded = match parse_pnpm_catalog_data_with_includes(&config.root, &yaml_source) {
                Ok(loaded) => loaded,
                Err(error) => {
                    report_malformed_pnpm_workspace_yaml(config, &yaml_path, error);
                    return None;
                }
            };
            let source_path = PathBuf::from(PNPM_WORKSPACE_FILE);
            let (included_sources, suppressed) = collect_yaml_catalog_suppressions(
                &source_path,
                &yaml_source,
                &loaded.data,
                &loaded.included_files,
            );
            (loaded.data, source_path, included_sources, suppressed)
        } else {
            let package_json_path = config.root.join(PACKAGE_JSON_FILE);
            let package_json_source = PackageJson::read_source(&package_json_path).ok()?;
            let data = parse_package_json_catalog_data(&package_json_source);
            if data.catalogs.is_empty() && data.empty_named_catalog_groups.is_empty() {
                return None;
            }
            (
                data,
                PathBuf::from(PACKAGE_JSON_FILE),
                Vec::new(),
                FxHashMap::default(),
            )
        };
    let consumer_pkg_paths = collect_consumer_pkg_paths(config, workspaces);
    let mut consumers = collect_catalog_consumers(&consumer_pkg_paths, &config.root);
    if source_path == Path::new(PNPM_WORKSPACE_FILE) {
        collect_pnpm_override_consumers(&config.root, &mut consumers);
    }

    Some(PnpmCatalogState {
        data,
        consumers,
        source_path,
        included_sources,
        source_is_delegated: false,
        catalog_suppressions,
        can_prove_unused,
    })
}

/// Record the degraded-continue diagnostic for a `pnpm-workspace.yaml` that
/// exists but fails to parse: catalog and override analysis proceeds with no
/// entries, and the cause surfaces in `workspace_diagnostics[]` JSON and as
/// one deduplicated stderr warning instead of being silently discarded.
pub fn report_malformed_pnpm_workspace_yaml(
    config: &ResolvedConfig,
    yaml_path: &Path,
    error: String,
) {
    record_workspace_diagnostics(
        config,
        vec![WorkspaceDiagnostic::new(
            &config.root,
            yaml_path.to_path_buf(),
            WorkspaceDiagnosticKind::MalformedPnpmWorkspaceYaml { error },
        )],
    );
}

/// Whether this run can prove a catalog entry unused.
///
/// A workspace pattern whose directory is missing, or an `ignoreWorkspaces`
/// entry that excluded at least one workspace, hides packages that can consume
/// catalog entries, so no entry can be proven unused in this run.
fn can_prove_unused_catalog_entries(config: &ResolvedConfig) -> bool {
    !config
        .ignore_workspaces
        .has_ignored_workspaces_for(&config.root)
        && !fallow_config::has_missing_workspace_pattern_dirs(
            &config.root,
            &config.workspace_patterns,
        )
}

/// Emit one `UnusedCatalogEntry` for every catalog entry not referenced by any
/// workspace `package.json` via the `catalog:` protocol. A catalog whose
/// consumers this run cannot all see gives no finding.
pub fn find_unused_catalog_entries(states: &[PnpmCatalogState]) -> Vec<UnusedCatalogEntry> {
    states.iter().flat_map(unused_catalog_entries_of).collect()
}

fn unused_catalog_entries_of(state: &PnpmCatalogState) -> Vec<UnusedCatalogEntry> {
    if !state.can_prove_unused || state.data.catalogs.is_empty() {
        return Vec::new();
    }

    let mut findings = Vec::new();
    for catalog in &state.data.catalogs {
        for entry in &catalog.entries {
            let entry_path = state.entry_source_path(entry.delegated_source.as_deref());
            let delegated = entry.delegated_source.is_some() || state.source_is_delegated;
            if !owns_reported_line_for(&entry_path, delegated, entry.location) {
                continue;
            }
            let key = ConsumerKey {
                package_name: entry.package_name.as_str(),
                catalog_name: catalog.name.as_str(),
            };
            let suppressed = state
                .catalog_suppressions
                .get(&entry_path)
                .is_some_and(|supps| supps.entries.contains(&entry.line));
            if suppressed || state.consumers.references.contains(&key.owned()) {
                continue;
            }

            let hardcoded_consumers = state
                .consumers
                .hardcoded
                .iter()
                .filter(|(name, _)| name == &entry.package_name)
                .map(|(_, path)| path.clone())
                .collect();

            findings.push(UnusedCatalogEntry {
                entry_name: entry.package_name.clone(),
                catalog_name: catalog.name.clone(),
                path: entry_path,
                line: entry.line,
                hardcoded_consumers,
                delegated,
            });
        }
    }

    findings
}

/// Emit one `EmptyCatalogGroup` for every named `catalogs.<name>:` group
/// that has no package entries. The top-level default `catalog:` map is
/// intentionally ignored.
pub fn find_empty_catalog_groups(states: &[PnpmCatalogState]) -> Vec<EmptyCatalogGroup> {
    states.iter().flat_map(empty_catalog_groups_of).collect()
}

/// Whether a finding can name the line of this key.
///
/// `fallow fix` and the editor quick fix delete the reported line of a
/// `pnpm-workspace.yaml` finding. A key in a flow mapping shares its
/// line with other keys, so it gives no finding. Delegated catalog files
/// are read-only for `fallow fix`, so their findings report their line.
fn owns_reported_line_for(source_path: &Path, is_delegated: bool, location: KeyLocation) -> bool {
    is_delegated
        || !fallow_types::catalog_source::is_pnpm_catalog_source(source_path)
        || matches!(location, KeyLocation::Block { .. })
}

fn empty_catalog_groups_of(state: &PnpmCatalogState) -> Vec<EmptyCatalogGroup> {
    state
        .data
        .empty_named_catalog_groups
        .iter()
        .filter_map(|group| {
            let group_path = state.entry_source_path(group.delegated_source.as_deref());
            let delegated = group.delegated_source.is_some() || state.source_is_delegated;
            // The fix deletes only the header line of an empty group, so a
            // group whose value spans more lines (`old: {\n}`) gives no finding.
            let one_line = match group.location {
                KeyLocation::Block { line, end_line } => line == end_line,
                _ => true,
            };
            (one_line && owns_reported_line_for(&group_path, delegated, group.location)).then(
                || EmptyCatalogGroup {
                    catalog_name: group.name.clone(),
                    path: group_path,
                    line: group.line,
                    delegated,
                },
            )
        })
        .collect()
}

/// Emit one `UnresolvedCatalogReference` for every `catalog:` / `catalog:<name>`
/// reference whose target catalog does not declare the consumed package.
///
/// `available_in_catalogs` lists OTHER catalogs in the same workspace that DO
/// declare the package, sorted lexicographically. When non-empty, the suggested
/// fix is to flip the reference to one of those catalogs; when empty, the fix
/// is to add the missing entry to the named catalog or to remove the reference.
///
/// Findings matching any rule in `ignore_rules` are suppressed.
pub fn find_unresolved_catalog_references(
    states: &[PnpmCatalogState],
    ignore_rules: &[CompiledIgnoreCatalogReferenceRule],
    root: &Path,
) -> Vec<UnresolvedCatalogReference> {
    states
        .iter()
        .flat_map(|state| unresolved_catalog_references_of(state, ignore_rules, root))
        .collect()
}

fn unresolved_catalog_references_of(
    state: &PnpmCatalogState,
    ignore_rules: &[CompiledIgnoreCatalogReferenceRule],
    root: &Path,
) -> Vec<UnresolvedCatalogReference> {
    let mut findings = Vec::new();

    for reference in &state.consumers.referenced_with_locations {
        if catalog_has_entry(
            &state.data,
            &reference.catalog_name,
            &reference.package_name,
        ) || state.consumers.is_overridden(reference)
        {
            continue;
        }

        let consumer_path_str = reference
            .consumer_path
            .strip_prefix(root)
            .unwrap_or(&reference.consumer_path)
            .to_string_lossy()
            .replace('\\', "/");
        if ignore_rules.iter().any(|rule| {
            rule.matches(
                &reference.package_name,
                &reference.catalog_name,
                &consumer_path_str,
            )
        }) {
            continue;
        }

        let available_in_catalogs = collect_available_in_catalogs(
            &state.data,
            &reference.package_name,
            &reference.catalog_name,
        );

        findings.push(UnresolvedCatalogReference {
            entry_name: reference.package_name.clone(),
            catalog_name: reference.catalog_name.clone(),
            path: reference.consumer_path.clone(),
            line: reference.line,
            available_in_catalogs,
        });
    }

    findings
}

fn catalog_has_entry(data: &PnpmCatalogData, catalog_name: &str, package_name: &str) -> bool {
    data.catalogs
        .iter()
        .filter(|catalog| catalog.name == catalog_name)
        .flat_map(|catalog| catalog.entries.iter())
        .any(|entry| entry.package_name == package_name)
}

fn collect_available_in_catalogs(
    data: &PnpmCatalogData,
    package_name: &str,
    excluded_catalog: &str,
) -> Vec<String> {
    let mut catalogs: Vec<String> = data
        .catalogs
        .iter()
        .filter(|catalog| catalog.name != excluded_catalog)
        .filter(|catalog| {
            catalog
                .entries
                .iter()
                .any(|entry| entry.package_name == package_name)
        })
        .map(|catalog| catalog.name.clone())
        .collect();
    catalogs.sort();
    catalogs.dedup();
    catalogs
}

/// Collect every `package.json` path that participates in the root project:
/// the project root plus each workspace package of the root project.
fn collect_consumer_pkg_paths(
    config: &ResolvedConfig,
    workspaces: &[&WorkspaceInfo],
) -> Vec<PathBuf> {
    let mut paths = Vec::with_capacity(workspaces.len() + 1);
    paths.push(config.root.join(PACKAGE_JSON_FILE));
    paths.extend(workspaces.iter().map(|ws| ws.root.join(PACKAGE_JSON_FILE)));
    paths
}

#[derive(Debug, Default)]
struct CatalogConsumers {
    /// `(package_name, catalog_name)` pairs referenced via `catalog:` protocol.
    /// Catalog name `"default"` covers both the bare `catalog:` and explicit
    /// `catalog:default` forms.
    references: FxHashSet<OwnedConsumerKey>,
    /// One entry per consumer-side `catalog:` reference, paired with the
    /// consumer `package.json` location for `unresolved-catalog-references`
    /// findings. Same package name appearing in `dependencies` AND
    /// `devDependencies` produces two entries.
    referenced_with_locations: Vec<ConsumerReference>,
    /// `(package_name, path)` pairs declaring the package with a hardcoded
    /// (non-`catalog:`) version range. Used to surface "this catalog entry
    /// is unreferenced, but these consumers declare a hardcoded version."
    hardcoded: Vec<(String, PathBuf)>,
    /// The override keys that pnpm applies before it resolves a `catalog:`
    /// reference to their target.
    overridden: Vec<OverriddenTarget>,
}

/// An override key that replaces a matching `catalog:` reference.
#[derive(Debug)]
struct OverriddenTarget {
    /// The parent name pattern, `None` for a key without a parent.
    parent: Option<String>,
    target: String,
    /// The only dependency group that a typed key (`vite:prod`) covers.
    group: Option<OverrideDependencyGroup>,
    syntax: PnpmOverrideSyntax,
}

impl OverriddenTarget {
    fn covers(&self, reference: &ConsumerReference) -> bool {
        let group_matches = self.group.is_none_or(|group| {
            reference.section.and_then(DepSection::override_group) == Some(group)
        });
        let parent_matches = self.parent.as_deref().is_none_or(|parent| {
            reference
                .consumer_package
                .as_deref()
                .is_some_and(|consumer| self.syntax.name_matches(parent, consumer))
        });
        group_matches
            && parent_matches
            && self
                .syntax
                .name_matches(&self.target, &reference.package_name)
    }
}

impl CatalogConsumers {
    /// Whether an override replaces this `package.json` reference before pnpm
    /// resolves it. A reference written in an override value is never
    /// replaced.
    fn is_overridden(&self, reference: &ConsumerReference) -> bool {
        if reference.from_override {
            return false;
        }
        self.overridden
            .iter()
            .any(|overridden| overridden.covers(reference))
    }
}

#[derive(Debug, Clone)]
struct ConsumerReference {
    package_name: String,
    catalog_name: String,
    consumer_path: PathBuf,
    line: u32,
    /// The `name` of the consumer `package.json`, `None` for an override.
    consumer_package: Option<String>,
    /// The dependency section of the reference, `None` for an override.
    section: Option<DepSection>,
    /// Whether the reference is an override value, not a `package.json`
    /// dependency.
    from_override: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct OwnedConsumerKey {
    package_name: String,
    catalog_name: String,
}

#[derive(Debug, Clone, Copy)]
struct ConsumerKey<'a> {
    package_name: &'a str,
    catalog_name: &'a str,
}

impl ConsumerKey<'_> {
    fn owned(self) -> OwnedConsumerKey {
        OwnedConsumerKey {
            package_name: self.package_name.to_string(),
            catalog_name: self.catalog_name.to_string(),
        }
    }
}

fn collect_catalog_consumers(pkg_paths: &[PathBuf], root: &Path) -> CatalogConsumers {
    let mut consumers = CatalogConsumers::default();
    for pkg_path in pkg_paths {
        collect_catalog_consumers_from_package(pkg_path, root, &mut consumers);
    }
    consumers
}

fn collect_catalog_consumers_from_package(
    pkg_path: &Path,
    root: &Path,
    consumers: &mut CatalogConsumers,
) {
    let Ok(raw_source) = PackageJson::read_source(pkg_path) else {
        return;
    };
    let Ok(pkg) = PackageJson::parse(&raw_source) else {
        return;
    };
    let relative_path = pkg_path
        .strip_prefix(root)
        .map_or_else(|_| pkg_path.to_path_buf(), Path::to_path_buf);
    let line_map = scan_dep_lines(&raw_source);
    let ctx = CatalogConsumerContext {
        line_map: &line_map,
        absolute_path: pkg_path,
        relative_path: &relative_path,
        package_name: pkg.name.as_deref(),
    };

    for (section, deps) in [
        (DepSection::Dependencies, pkg.dependencies.as_ref()),
        (DepSection::DevDependencies, pkg.dev_dependencies.as_ref()),
        (DepSection::PeerDependencies, pkg.peer_dependencies.as_ref()),
        (
            DepSection::OptionalDependencies,
            pkg.optional_dependencies.as_ref(),
        ),
    ] {
        let Some(deps) = deps else {
            continue;
        };
        for (name, version) in deps {
            collect_catalog_consumer_dependency(consumers, name, version, section, &ctx);
        }
    }
}

/// Per-package location context for catalog consumer attribution.
struct CatalogConsumerContext<'a> {
    line_map: &'a DepLineMap<'a>,
    absolute_path: &'a Path,
    relative_path: &'a Path,
    package_name: Option<&'a str>,
}

fn collect_catalog_consumer_dependency(
    consumers: &mut CatalogConsumers,
    name: &str,
    version: &str,
    section: DepSection,
    ctx: &CatalogConsumerContext<'_>,
) {
    if let Some(catalog) = parse_catalog_reference(version) {
        consumers.references.insert(OwnedConsumerKey {
            package_name: name.to_string(),
            catalog_name: catalog.to_string(),
        });
        let line = ctx.line_map.line_for(section, name).unwrap_or(1);
        consumers.referenced_with_locations.push(ConsumerReference {
            package_name: name.to_string(),
            catalog_name: catalog.to_string(),
            consumer_path: ctx.absolute_path.to_path_buf(),
            line,
            consumer_package: ctx.package_name.map(str::to_owned),
            section: Some(section),
            from_override: false,
        });
    } else if is_hardcoded_version(version) {
        consumers
            .hardcoded
            .push((name.to_string(), ctx.relative_path.to_path_buf()));
    }
}

/// Record `catalog:` values in pnpm overrides as catalog consumers.
///
/// pnpm resolves the `catalog:` protocol in the `overrides` section of
/// `pnpm-workspace.yaml`. pnpm 10 and earlier also read `pnpm.overrides` and
/// the top-level `resolutions` of the root `package.json`; pnpm 11 and later
/// ignore both. When these `package.json` sources are not empty, pnpm 10 and
/// earlier ignore the `pnpm-workspace.yaml` overrides. pnpm before 10.5.1
/// does not read the `pnpm-workspace.yaml` overrides at all. pnpm looks up the
/// catalog entry by the override target package, so
/// `"parent>child": "catalog:x"` consumes the `child` entry of catalog `x`. A
/// malformed `pnpm-workspace.yaml` is already reported by the caller.
///
/// The same sources also fill `CatalogConsumers::overridden`.
fn collect_pnpm_override_consumers(root: &Path, consumers: &mut CatalogConsumers) {
    let syntax = PnpmOverrideSyntax::for_declared(
        PackageJson::read_source(&root.join(PACKAGE_JSON_FILE))
            .ok()
            .and_then(|source| serde_json::from_str::<serde_json::Value>(&source).ok())
            .as_ref()
            .and_then(DeclaredPackageManager::from_manifest),
    );
    for (data, source_path) in pnpm_override_sources(root) {
        collect_override_entries(&data, &source_path, consumers);
        collect_overridden_targets(&data, syntax, consumers);
    }
}

/// The override sources that the declared pnpm version reads, with the file
/// each one comes from.
fn pnpm_override_sources(root: &Path) -> Vec<(PnpmOverrideData, PathBuf)> {
    let mut sources = Vec::new();
    let package_json_path = root.join(PACKAGE_JSON_FILE);
    let package_json_source = PackageJson::read_source(&package_json_path).ok();
    let yaml_ignored = package_json_source
        .as_deref()
        .and_then(|source| serde_json::from_str::<serde_json::Value>(source).ok())
        .is_some_and(|manifest| pnpm_workspace_overrides_ignored(&manifest).is_some());

    let yaml_path = root.join(PNPM_WORKSPACE_FILE);
    if !yaml_ignored
        && let Some(data) = read_project_file(root, &yaml_path)
            .and_then(|source| parse_pnpm_workspace_overrides(&source).ok())
    {
        sources.push((data, yaml_path));
    }

    let Some(source) = package_json_source else {
        return sources;
    };
    let reads = PackageJsonOverrideReads::for_pnpm_major(declared_pnpm_major(&source));
    if !reads.pnpm_overrides {
        return sources;
    }
    let overrides = parse_pnpm_package_json_overrides(&source);
    let resolutions = reads
        .resolutions
        .then(|| pnpm_resolutions(&source, &overrides));
    sources.push((overrides, package_json_path.clone()));
    if let Some(resolutions) = resolutions {
        sources.push((resolutions, package_json_path));
    }
    sources
}

/// Record the override keys that replace a `catalog:` reference before pnpm
/// resolves it: a key with no version selector, whose value is not a `$`
/// reference to a direct dependency and not a `catalog:` value. pnpm before
/// 12.17.0 cannot parse a key with a dependency-group suffix. A `catalog:`
/// value fails on its own when the entry is missing, and the override
/// reference reports it.
fn collect_overridden_targets(
    data: &PnpmOverrideData,
    syntax: PnpmOverrideSyntax,
    consumers: &mut CatalogConsumers,
) {
    for entry in &data.entries {
        let Some(parsed_key) = entry.parsed_key.as_ref() else {
            continue;
        };
        let Some(value) = entry.raw_value.as_deref() else {
            continue;
        };
        if parsed_key.target_version_selector.is_some()
            || parsed_key.parent_version_selector.is_some()
            || (syntax == PnpmOverrideSyntax::Literal
                && parsed_key.target_dependency_group.is_some())
            || value.starts_with('$')
            || parse_catalog_reference(value).is_some()
        {
            continue;
        }
        consumers.overridden.push(OverriddenTarget {
            parent: parsed_key.parent_package.clone(),
            target: parsed_key.target_package.clone(),
            group: parsed_key.target_dependency_group,
            syntax,
        });
    }
}

/// The top-level `resolutions` entries that pnpm 10 applies. pnpm parses
/// these keys with its own override grammar (a yarn path such as `a/b` fails
/// the install), and a key in `pnpm.overrides` replaces the same key here.
fn pnpm_resolutions(source: &str, pnpm_overrides: &PnpmOverrideData) -> PnpmOverrideData {
    let shadowed: FxHashSet<&str> = pnpm_overrides
        .entries
        .iter()
        .map(|entry| entry.raw_key.as_str())
        .collect();
    let mut data = parse_bun_package_json_resolutions(source);
    data.entries
        .retain(|entry| !shadowed.contains(entry.raw_key.as_str()));
    for entry in &mut data.entries {
        entry.parsed_key = parse_override_key(&entry.raw_key);
    }
    data
}

fn collect_override_entries(
    data: &PnpmOverrideData,
    source_path: &Path,
    consumers: &mut CatalogConsumers,
) {
    for entry in &data.entries {
        let Some(parsed_key) = entry.parsed_key.as_ref() else {
            continue;
        };
        let Some(catalog) = entry.raw_value.as_deref().and_then(parse_catalog_reference) else {
            continue;
        };
        let package_name = parsed_key.target_package.clone();
        consumers.references.insert(OwnedConsumerKey {
            package_name: package_name.clone(),
            catalog_name: catalog.to_string(),
        });
        consumers.referenced_with_locations.push(ConsumerReference {
            package_name,
            catalog_name: catalog.to_string(),
            consumer_path: source_path.to_path_buf(),
            line: entry.line,
            consumer_package: None,
            section: None,
            from_override: true,
        });
    }
}

/// Parse a `catalog:` protocol value. Returns the catalog name (`"default"`
/// for bare `catalog:` and explicit `catalog:default`, or the named catalog).
/// Returns `None` for any non-catalog version string.
fn parse_catalog_reference(value: &str) -> Option<&str> {
    let rest = value.strip_prefix("catalog:")?;
    if rest.is_empty() || rest == "default" {
        Some("default")
    } else {
        Some(rest)
    }
}

/// Identify version strings that represent a hardcoded version range, as
/// opposed to a workspace cross-reference (`workspace:*`, `workspace:^`),
/// a filesystem path (`file:..`), or a symlinked dependency (`link:..`).
/// Catalog references are handled by the caller and never reach this
/// function. Surfacing only true hardcoded ranges keeps
/// `hardcoded_consumers` actionable: the user can decide whether to switch
/// the consumer to `catalog:` rather than chase an internal workspace
/// reference.
fn is_hardcoded_version(value: &str) -> bool {
    !(value.starts_with("workspace:")
        || value.starts_with("file:")
        || value.starts_with("link:")
        || value.starts_with("portal:"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum DepSection {
    Dependencies,
    DevDependencies,
    PeerDependencies,
    OptionalDependencies,
}

impl DepSection {
    /// The dependency group of a typed override key that covers this
    /// section. No typed key covers `devDependencies`.
    const fn override_group(self) -> Option<OverrideDependencyGroup> {
        match self {
            Self::Dependencies => Some(OverrideDependencyGroup::Prod),
            Self::OptionalDependencies => Some(OverrideDependencyGroup::Optional),
            Self::PeerDependencies => Some(OverrideDependencyGroup::Peer),
            Self::DevDependencies => None,
        }
    }
}

const DEP_SECTIONS: &[DepSection] = &[
    DepSection::Dependencies,
    DepSection::DevDependencies,
    DepSection::PeerDependencies,
    DepSection::OptionalDependencies,
];

impl DepSection {
    const fn json_key(self) -> &'static str {
        match self {
            Self::Dependencies => DEPENDENCIES,
            Self::DevDependencies => DEV_DEPENDENCIES,
            Self::PeerDependencies => PEER_DEPENDENCIES,
            Self::OptionalDependencies => OPTIONAL_DEPENDENCIES,
        }
    }

    fn from_json_key(key: &str) -> Option<Self> {
        DEP_SECTIONS
            .iter()
            .copied()
            .find(|section| section.json_key() == key)
    }
}

/// Maps `(section, package_name)` to its 1-based line number in the
/// `package.json` source, so an `unresolved-catalog-references` finding can
/// point at the reference. A duplicate key keeps its first line.
#[derive(Debug, Default)]
struct DepLineMap<'a> {
    lines: FxHashMap<(DepSection, &'a str), u32>,
}

impl DepLineMap<'_> {
    fn line_for(&self, section: DepSection, package_name: &str) -> Option<u32> {
        self.lines.get(&(section, package_name)).copied()
    }
}

fn scan_dep_lines(source: &str) -> DepLineMap<'_> {
    let mut lines = FxHashMap::default();
    visit_section_keys::<Infallible>(source, |section, key, line| {
        if let Some(section) = DepSection::from_json_key(section) {
            lines.entry((section, key)).or_insert(line);
        }
        ControlFlow::Continue(())
    });
    DepLineMap { lines }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_group_over_several_lines_gives_no_finding() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            dir.path().join("pnpm-workspace.yaml"),
            "catalogs:\n  old: {\n    }\n  tagged: !!map {\n    }\n  gone: {}\n",
        )
        .expect("write pnpm-workspace.yaml");
        let config = fallow_config::FallowConfig::default().resolve(
            dir.path().to_path_buf(),
            fallow_config::OutputFormat::Human,
            1,
            true,
            true,
            None,
        );
        let state = gather_pnpm_catalog_state(&config, &[], true).expect("valid catalog");
        let groups: Vec<_> = find_empty_catalog_groups(&[state])
            .into_iter()
            .map(|group| (group.catalog_name, group.line))
            .collect();
        assert_eq!(groups, [("gone".to_string(), 6)]);
    }

    #[test]
    fn malformed_pnpm_workspace_yaml_records_a_diagnostic_and_skips_catalog_analysis() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            dir.path().join("pnpm-workspace.yaml"),
            "catalog:\n  react: ^18.2.0\n{this is\nnot: valid: yaml: at: all\n",
        )
        .expect("write pnpm-workspace.yaml");
        let config = fallow_config::FallowConfig::default().resolve(
            dir.path().to_path_buf(),
            fallow_config::OutputFormat::Human,
            1,
            true,
            true,
            None,
        );

        assert!(
            gather_pnpm_catalog_state(&config, &[], true).is_none(),
            "an unparsed catalog must not report every `catalog:` reference as unresolved"
        );
        let diagnostics = fallow_config::workspace_diagnostics_for(&config);
        assert!(
            diagnostics.iter().any(|d| matches!(
                d.kind,
                WorkspaceDiagnosticKind::MalformedPnpmWorkspaceYaml { .. }
            )),
            "expected a malformed-pnpm-workspace-yaml diagnostic: {diagnostics:?}"
        );
    }

    /// Write a pnpm root with a `packages/app` workspace, then return the
    /// unresolved catalog references and the workspace list.
    fn unresolved_for(
        root_manifest: &str,
        workspace_yaml: &str,
        app_manifest: &str,
    ) -> Vec<(String, String)> {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        std::fs::write(root.join("package.json"), root_manifest).expect("write root");
        std::fs::write(root.join("pnpm-workspace.yaml"), workspace_yaml).expect("write yaml");
        let app = root.join("packages/app");
        std::fs::create_dir_all(&app).expect("mkdir");
        std::fs::write(app.join("package.json"), app_manifest).expect("write app");
        let config = fallow_config::FallowConfig::default().resolve(
            root.to_path_buf(),
            fallow_config::OutputFormat::Human,
            1,
            true,
            true,
            None,
        );
        let workspaces = fallow_config::discover_workspaces(root);
        let state = gather_pnpm_catalog_states(&config, &workspaces)
            .into_iter()
            .next()
            .expect("catalog state");
        unresolved_catalog_references_of(&state, &[], root)
            .into_iter()
            .map(|finding| {
                let path = finding
                    .path
                    .strip_prefix(root)
                    .unwrap_or(&finding.path)
                    .to_string_lossy()
                    .replace('\\', "/");
                (finding.entry_name, path)
            })
            .collect()
    }

    const APP_USES_VITE: &str =
        r#"{"name":"app","devDependencies":{"vite":"catalog:","tool":"catalog:"}}"#;

    fn yaml_with_overrides(overrides: &str) -> String {
        format!("packages:\n  - packages/*\ncatalog:\n  lodash: ^4.0.0\noverrides:\n{overrides}")
    }

    #[test]
    fn plain_override_key_suppresses_the_unresolved_reference() {
        let found = unresolved_for(
            r#"{"name":"root"}"#,
            &yaml_with_overrides("  vite: workspace:@demo/core@*\n  tool: ^1.0.0\n"),
            APP_USES_VITE,
        );
        assert!(found.is_empty(), "{found:?}");
    }

    #[test]
    fn override_key_with_a_version_selector_does_not_suppress() {
        let found = unresolved_for(
            r#"{"name":"root"}"#,
            &yaml_with_overrides("  vite@^5: ^5.4.0\n  tool@*: ^1.0.0\n"),
            APP_USES_VITE,
        );
        assert_eq!(found.len(), 2, "{found:?}");
    }

    #[test]
    fn parent_override_key_suppresses_only_for_that_consumer() {
        let found = unresolved_for(
            r#"{"name":"root"}"#,
            &yaml_with_overrides("  app>vite: ^5.4.0\n  other>tool: ^1.0.0\n"),
            APP_USES_VITE,
        );
        assert_eq!(
            found,
            [("tool".to_owned(), "packages/app/package.json".to_owned())]
        );
    }

    #[test]
    fn bom_prefixed_manifest_keeps_its_catalog_references() {
        let found = unresolved_for(
            r#"{"name":"root"}"#,
            "packages:\n  - packages/*\ncatalog:\n  lodash: ^4.0.0\n",
            "\u{FEFF}{\"name\":\"app\",\"devDependencies\":{\"vite\":\"catalog:\"}}",
        );
        assert_eq!(
            found,
            [("vite".to_owned(), "packages/app/package.json".to_owned())]
        );
    }

    #[test]
    fn dollar_override_value_does_not_suppress() {
        let found = unresolved_for(
            r#"{"name":"root","devDependencies":{"vite":"^5.4.0"}}"#,
            &yaml_with_overrides("  vite: $vite\n"),
            r#"{"name":"app","devDependencies":{"vite":"catalog:"}}"#,
        );
        assert_eq!(found.len(), 1, "{found:?}");
    }

    #[test]
    fn override_with_an_unresolved_catalog_value_is_still_reported() {
        let found = unresolved_for(
            r#"{"name":"root"}"#,
            &yaml_with_overrides("  vite: 'catalog:'\n"),
            r#"{"name":"app","devDependencies":{"vite":"catalog:"}}"#,
        );
        let paths: Vec<&str> = found.iter().map(|(_, path)| path.as_str()).collect();
        assert_eq!(
            paths,
            ["packages/app/package.json", "pnpm-workspace.yaml"],
            "{found:?}"
        );
    }

    #[test]
    fn pnpm_11_ignores_package_json_overrides_for_the_suppression() {
        let yaml = "packages:\n  - packages/*\ncatalog:\n  lodash: ^4.0.0\n";
        let manifest = |pnpm: &str| {
            format!(
                r#"{{"name":"root","packageManager":"pnpm@{pnpm}","pnpm":{{"overrides":{{"vite":"^5.4.0"}}}}}}"#
            )
        };
        let app = r#"{"name":"app","devDependencies":{"vite":"catalog:"}}"#;
        assert!(unresolved_for(&manifest("10.20.0"), yaml, app).is_empty());
        assert_eq!(unresolved_for(&manifest("11.28.5"), yaml, app).len(), 1);
    }

    #[test]
    fn independent_pnpm_project_resolves_against_its_own_catalog() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        std::fs::write(root.join("package.json"), r#"{"name":"root"}"#).expect("write root");
        std::fs::write(
            root.join("pnpm-workspace.yaml"),
            "packages:\n  - packages/*\ncatalog:\n  vue: ^3.5.0\n",
        )
        .expect("write yaml");
        std::fs::create_dir_all(root.join("packages")).expect("mkdir packages");
        let docs = root.join("docs");
        std::fs::create_dir_all(&docs).expect("mkdir");
        std::fs::write(
            docs.join("package.json"),
            r#"{"name":"docs","dependencies":{"vue":"catalog:","vitepress":"catalog:"}}"#,
        )
        .expect("write docs");
        std::fs::write(
            docs.join("pnpm-workspace.yaml"),
            "catalog:\n  vitepress: ^1.0.0\n",
        )
        .expect("write docs yaml");
        let config = fallow_config::FallowConfig::default().resolve(
            root.to_path_buf(),
            fallow_config::OutputFormat::Human,
            1,
            true,
            true,
            None,
        );
        let workspaces =
            fallow_config::discover_workspaces_with_patterns(root, &["docs".to_owned()]);
        assert!(
            workspaces.iter().any(|ws| ws.name == "docs"),
            "{workspaces:?}"
        );

        let states = gather_pnpm_catalog_states(&config, &workspaces);
        let [root_state, docs_state] = states.as_slice() else {
            panic!("expected a root and a docs catalog state");
        };

        assert!(unresolved_catalog_references_of(root_state, &[], root).is_empty());
        let unused: Vec<String> = unused_catalog_entries_of(root_state)
            .into_iter()
            .map(|entry| entry.entry_name)
            .collect();
        assert_eq!(
            unused,
            ["vue"],
            "the docs reference does not use the root entry"
        );

        assert!(unused_catalog_entries_of(docs_state).is_empty());
        let unresolved: Vec<(String, PathBuf)> =
            unresolved_catalog_references_of(docs_state, &[], root)
                .into_iter()
                .map(|finding| (finding.entry_name, finding.path))
                .collect();
        assert_eq!(
            unresolved,
            [("vue".to_owned(), docs.join("package.json"))],
            "the docs catalog does not declare vue"
        );
    }

    #[test]
    fn parses_bare_catalog_as_default() {
        assert_eq!(parse_catalog_reference("catalog:"), Some("default"));
        assert_eq!(parse_catalog_reference("catalog:default"), Some("default"));
    }

    #[test]
    fn parses_named_catalog() {
        assert_eq!(parse_catalog_reference("catalog:react17"), Some("react17"));
    }

    #[test]
    fn non_catalog_versions_return_none() {
        assert_eq!(parse_catalog_reference("^18.2.0"), None);
        assert_eq!(parse_catalog_reference("workspace:*"), None);
        assert_eq!(parse_catalog_reference("npm:other-pkg@^1.0.0"), None);
        assert_eq!(parse_catalog_reference(""), None);
    }

    #[test]
    fn workspace_and_link_protocols_are_not_hardcoded() {
        assert!(!is_hardcoded_version("workspace:*"));
        assert!(!is_hardcoded_version("workspace:^"));
        assert!(!is_hardcoded_version("workspace:~"));
        assert!(!is_hardcoded_version("file:../other-pkg"));
        assert!(!is_hardcoded_version("link:../symlinked"));
        assert!(!is_hardcoded_version("portal:../portal"));
    }

    #[test]
    fn semver_ranges_and_npm_specs_are_hardcoded() {
        assert!(is_hardcoded_version("^1.0.0"));
        assert!(is_hardcoded_version("~2.5.0"));
        assert!(is_hardcoded_version("1.2.3"));
        assert!(is_hardcoded_version(">=1.0.0 <2.0.0"));
        assert!(is_hardcoded_version("npm:other-pkg@^1.0.0"));
        assert!(is_hardcoded_version("github:user/repo#commit"));
        assert!(is_hardcoded_version("https://example.com/pkg.tgz"));
    }

    #[test]
    fn scan_dep_lines_captures_each_section() {
        let source = r#"{
  "name": "demo",
  "dependencies": {
    "react": "catalog:react17",
    "lodash": "^4.0.0"
  },
  "devDependencies": {
    "vitest": "catalog:"
  }
}
"#;
        let map = scan_dep_lines(source);
        assert_eq!(map.line_for(DepSection::Dependencies, "react"), Some(4));
        assert_eq!(map.line_for(DepSection::Dependencies, "lodash"), Some(5));
        assert_eq!(map.line_for(DepSection::DevDependencies, "vitest"), Some(8));
        assert_eq!(map.line_for(DepSection::Dependencies, "vitest"), None);
    }

    #[test]
    fn scan_dep_lines_ignores_nested_object_keys() {
        let source = r#"{
  "peerDependencies": {
    "react": "*"
  },
  "peerDependenciesMeta": {
    "react": {
      "optional": true
    }
  }
}
"#;
        let map = scan_dep_lines(source);
        assert_eq!(map.line_for(DepSection::PeerDependencies, "react"), Some(3));
        assert_eq!(map.lines.len(), 1);
    }

    #[test]
    fn scan_dep_lines_ignores_a_section_name_below_the_top_level() {
        let source = r#"{
  "pnpm": { "overrides": { "foo": "1" } },
  "overrides": {
    "foo": {
      "dependencies": {
        "react": "catalog:"
      }
    }
  },
  "dependencies": {
    "react": "catalog:"
  }
}
"#;
        let map = scan_dep_lines(source);
        assert_eq!(map.line_for(DepSection::Dependencies, "react"), Some(11));
    }

    #[test]
    fn scan_dep_lines_keeps_the_first_line_of_a_duplicate_key() {
        let source = r#"{
  "optionalDependencies": {
    "fsevents": "catalog:",
    "fsevents": "catalog:other"
  }
}
"#;
        let map = scan_dep_lines(source);
        assert_eq!(
            map.line_for(DepSection::OptionalDependencies, "fsevents"),
            Some(3)
        );
    }

    #[test]
    fn scan_dep_lines_skips_comments_and_string_values() {
        let source = r#"{
  "description": "\"dependencies\": { \"react\": 1 }",
  // "dependencies": { "react": "catalog:" },
  "dependencies": {
    /* "react": "catalog:" */
    "vue": "{",
    "react": "catalog:"
  }
}
"#;
        let map = scan_dep_lines(source);
        assert_eq!(map.line_for(DepSection::Dependencies, "react"), Some(7));
        assert_eq!(map.line_for(DepSection::Dependencies, "vue"), Some(6));
    }

    #[test]
    fn scan_dep_lines_reads_sections_that_share_a_line() {
        let source = "{\"name\":\"demo\",\"devDependencies\":{\"vitest\":\"catalog:\"},\n\"dependencies\":{\"react\":\"catalog:\"}}";
        let map = scan_dep_lines(source);
        assert_eq!(map.line_for(DepSection::DevDependencies, "vitest"), Some(1));
        assert_eq!(map.line_for(DepSection::Dependencies, "react"), Some(2));
    }

    #[test]
    fn declared_pnpm_major_reads_the_package_manager_field() {
        let major = |field: &str| declared_pnpm_major(&format!(r#"{{"packageManager":{field}}}"#));
        assert_eq!(major(r#""pnpm@10.34.5""#), Some(10));
        assert_eq!(major(r#""pnpm@11.28.3+sha512.0123abcd""#), Some(11));
        assert_eq!(major(r#""pnpm@9""#), Some(9));
        assert_eq!(major(r#""yarn@4.5.0""#), None);
        assert_eq!(major(r#""pnpm@latest""#), None);
        assert_eq!(major("10"), None);
        assert_eq!(declared_pnpm_major("{}"), None);
        assert_eq!(declared_pnpm_major("not json"), None);
    }

    #[test]
    fn collect_available_in_catalogs_excludes_the_unresolved_one() {
        let data = parse_pnpm_catalog_data(
            r"
catalogs:
  react17:
    react: ^17.0.2
  react18:
    react: ^18.2.0
",
        )
        .expect("valid yaml");
        let available = collect_available_in_catalogs(&data, "react", "react17");
        assert_eq!(available, vec!["react18".to_string()]);
    }

    #[test]
    fn catalog_has_entry_default_form() {
        let data = parse_pnpm_catalog_data(
            r"
catalog:
  react: ^18.2.0
",
        )
        .expect("valid yaml");
        assert!(catalog_has_entry(&data, "default", "react"));
        assert!(!catalog_has_entry(&data, "default", "vue"));
        assert!(!catalog_has_entry(&data, "react17", "react"));
    }
}
