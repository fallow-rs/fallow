//! The peer-dependency closure of the unused-dependency check and of the
//! dependency trace, and the packages that start it.

use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError, RwLock};

use dashmap::DashMap;
use rustc_hash::{FxBuildHasher, FxHashMap, FxHashSet};

use fallow_config::PackageJson;
use fallow_types::trace::PeerClosureSeeds;

use crate::graph::ModuleGraph;

use super::{
    WorkspaceOwnershipIndex, collect_workspace_used_packages, is_package_json_ignored_under,
    required::credited_plugin_tooling,
};

/// Looks up the peers of installed packages for peer closures.
///
/// One resolver serves the root closure and every workspace closure, also from
/// parallel threads. The cache key is the folder that holds a `node_modules`
/// and the package name, not the root that starts the lookup. Thus the
/// workspaces of a monorepo that walk to the same root `node_modules` check
/// and load each installed manifest one time.
pub(super) struct PeerDependencyResolver {
    /// The lookups of each folder that a lookup visited, or `None` when
    /// `<dir>/node_modules` is not a directory. A closure reads this map one
    /// time for each ancestor of its root, not for each package.
    bases: RwLock<FxHashMap<PathBuf, Option<Arc<NodeModulesDir>>>>,
    /// The lookups beside a host package, by the manifest of the host and the
    /// name of the peer. Many workspaces can use the same host.
    beside: DashMap<(HostManifest, String), ManifestLookup, FxBuildHasher>,
    /// The project scope base that an installed manifest must resolve in.
    scope: PathBuf,
    /// Local package names (root and workspace manifests) that do not require
    /// an external `node_modules` install to verify peer completeness.
    workspace_names: FxHashSet<String>,
    /// Package manifest paths (`<package_root>/package.json`) whose peer
    /// closure could not read at least one required installed manifest.
    incomplete_manifests: RwLock<FxHashSet<PathBuf>>,
}

/// Outcome of the unused-dependency scan together with the manifests whose
/// peer-dependency closure was incomplete.
pub(in crate::analyze) struct UnusedDependencyScanResult {
    pub(in crate::analyze) prod: Vec<crate::results::UnusedDependency>,
    pub(in crate::analyze) dev: Vec<crate::results::UnusedDependency>,
    pub(in crate::analyze) optional: Vec<crate::results::UnusedDependency>,
    pub(in crate::analyze) incomplete_peer_manifests: FxHashSet<PathBuf>,
}

impl UnusedDependencyScanResult {
    pub(super) fn from_parts(
        prod: Vec<crate::results::UnusedDependency>,
        dev: Vec<crate::results::UnusedDependency>,
        optional: Vec<crate::results::UnusedDependency>,
        resolver: PeerDependencyResolver,
    ) -> Self {
        Self {
            prod,
            dev,
            optional,
            incomplete_peer_manifests: resolver.into_incomplete_manifests(),
        }
    }
}

/// How a package entered a peer-dependency closure queue.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SeedOrigin {
    /// Directly imported by a module in the package scope.
    Imported,
    /// Seeded from scripts, plugin references, or credited plugin tooling.
    Extra,
    /// Discovered from the peers of an installed manifest.
    ExpandedPeer,
}

/// The path of an installed manifest that lists a peer.
type HostManifest = Arc<Path>;

/// Outcome of looking up a package's installed manifest along a `node_modules` chain.
#[derive(Clone)]
enum ManifestLookup {
    Found(Arc<[InstalledPeer]>, HostManifest),
    Unreadable,
    Absent,
}

/// The result of each package name that a lookup checked in one
/// `node_modules` folder. The map is sharded, so the parallel workspace
/// closures do not wait for one lock.
type NodeModulesLookups = DashMap<String, InstalledManifest, FxBuildHasher>;

/// Indexed view of one `node_modules` directory and its cached peer lookups.
struct NodeModulesDir {
    /// Top-level entries read once from `node_modules` (unscoped package names
    /// and `@scope` directory names). `None` when directory listing failed and
    /// callers must probe directly.
    top_level: Option<FxHashSet<String>>,
    /// Lazily indexed package basenames inside a `@scope` directory, populated
    /// only when a lookup queries a `@scope` that exists in `top_level`.
    scoped: DashMap<String, Option<FxHashSet<String>>, FxBuildHasher>,
    lookups: NodeModulesLookups,
}

impl NodeModulesDir {
    fn index(node_modules: &Path) -> Option<Arc<Self>> {
        match std::fs::read_dir(node_modules) {
            Ok(entries) => Some(Arc::new(Self {
                top_level: Some(collect_dir_names(entries)),
                scoped: DashMap::default(),
                lookups: NodeModulesLookups::default(),
            })),
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                ) =>
            {
                None
            }
            Err(_) => node_modules.is_dir().then(|| {
                Arc::new(Self {
                    top_level: None,
                    scoped: DashMap::default(),
                    lookups: NodeModulesLookups::default(),
                })
            }),
        }
    }

    fn may_contain(&self, base: &Path, package_name: &str) -> bool {
        let Some(top_level) = &self.top_level else {
            return true;
        };
        let Some((scope, rest)) = package_name.split_once('/') else {
            return top_level.contains(package_name);
        };
        if !scope.starts_with('@') || rest.contains('/') {
            return true;
        }
        if !top_level.contains(scope) {
            return false;
        }
        if let Some(cached) = self.scoped.get(scope) {
            return cached.as_ref().is_none_or(|names| names.contains(rest));
        }
        let scope_dir = base.join("node_modules").join(scope);
        let names = std::fs::read_dir(&scope_dir).ok().map(collect_dir_names);
        let present = names.as_ref().is_none_or(|set| set.contains(rest));
        self.scoped.insert(scope.to_string(), names);
        present
    }
}

fn collect_dir_names(entries: std::fs::ReadDir) -> FxHashSet<String> {
    let mut names = FxHashSet::default();
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str() else {
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        names.insert(name.to_string());
    }
    names
}

/// The result of one package name in one `node_modules` folder.
#[derive(Clone)]
enum InstalledManifest {
    /// No `package.json` for the package in this folder. The lookup goes on
    /// to the next ancestor.
    Absent,
    /// A `package.json` exists in this folder, so the lookup stops here, but
    /// it could not be loaded (malformed JSON, unreadable, or outside scope).
    Unreadable,
    /// The `package.json` loaded cleanly. The lookup stops here.
    Peers(Arc<[InstalledPeer]>),
}

/// One peer of an installed package.
struct InstalledPeer {
    name: String,
    /// `peerDependenciesMeta.<name>.optional` is set.
    optional: bool,
}

impl PeerDependencyResolver {
    /// A resolver for the project at `project_root`. An installed manifest
    /// must resolve inside the scope base of that root (see
    /// [`fallow_config::project_scope_base`]), so a pnpm or Bun store link
    /// of a workspace package into the root store loads. A link to a package
    /// of a pnpm or Bun global store loads too.
    pub(super) fn new(project_root: &Path) -> Self {
        Self::with_workspace_names(project_root, FxHashSet::default())
    }

    fn with_workspace_names(project_root: &Path, workspace_names: FxHashSet<String>) -> Self {
        Self {
            bases: RwLock::new(FxHashMap::default()),
            beside: DashMap::default(),
            scope: fallow_config::project_scope_base(project_root),
            workspace_names,
            incomplete_manifests: RwLock::new(FxHashSet::default()),
        }
    }

    /// A resolver initialized with the local package names of `root_name` and `workspaces`.
    pub(super) fn for_project(
        project_root: &Path,
        root_name: Option<&str>,
        workspaces: &[fallow_config::WorkspaceInfo],
    ) -> Self {
        Self::with_workspace_names(
            project_root,
            Self::workspace_name_set(root_name, workspaces),
        )
    }

    /// Collect local root and workspace package names for completeness filtering.
    fn workspace_name_set(
        root_name: Option<&str>,
        workspaces: &[fallow_config::WorkspaceInfo],
    ) -> FxHashSet<String> {
        root_name
            .into_iter()
            .chain(workspaces.iter().map(|ws| ws.name.as_str()))
            .filter(|name| !name.is_empty())
            .map(str::to_string)
            .collect()
    }

    /// The `package.json` paths whose peer closures missed at least one
    /// required installed manifest.
    fn into_incomplete_manifests(self) -> FxHashSet<PathBuf> {
        self.incomplete_manifests
            .into_inner()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Every package that a seed package lists as a peer, directly or through
    /// another credited peer, mapped to the packages that list it.
    ///
    /// Optional peers (`peerDependenciesMeta.<name>.optional`) count too: a
    /// project lists an optional peer of a package it uses to turn on a feature
    /// of that package, which loads the peer at runtime where the import graph
    /// does not see it. Only used packages seed the closure, so the peers of an
    /// unused package get no credit.
    ///
    /// A required peer always passes credit on to its own peers, because the
    /// host needs it. An optional peer passes credit on only when `listed`
    /// (the names that the root and workspace manifests declare) contains it.
    /// An optional peer that the project does not list is not turned on, so
    /// its peers get no credit through it.
    pub(super) fn peer_dependency_closure<'b>(
        &self,
        package_root: &Path,
        seeds: impl IntoIterator<Item = &'b str>,
        listed: &FxHashSet<String>,
    ) -> FxHashMap<String, Vec<String>> {
        let chain = self.node_modules_chain(package_root);
        let mut hosts_by_peer: FxHashMap<String, Vec<String>> = FxHashMap::default();
        let mut expanded = FxHashSet::default();
        let mut queue: Vec<(String, Option<HostManifest>)> = seeds
            .into_iter()
            .map(|seed| (seed.to_string(), None))
            .collect();

        while let Some((package_name, host)) = queue.pop() {
            if !expanded.insert(package_name.clone()) {
                continue;
            }

            if let ManifestLookup::Found(peers, manifest) =
                self.lookup_with_host(&chain, &package_name, host.as_ref())
            {
                for peer in peers.iter() {
                    if !peer.optional || listed.contains(peer.name.as_str()) {
                        queue.push((peer.name.clone(), Some(Arc::clone(&manifest))));
                    }
                    hosts_by_peer
                        .entry(peer.name.clone())
                        .or_default()
                        .push(package_name.clone());
                }
            }
        }

        hosts_by_peer
    }

    /// Compute the peer-dependency closure for `package_root` and record
    /// `package_root/package.json` as incomplete when any used external package
    /// manifest could not be loaded from `node_modules`.
    pub(super) fn peer_dependency_closure_checked<'b>(
        &self,
        package_root: &Path,
        imported: &FxHashSet<&'b str>,
        extra_seeds: impl IntoIterator<Item = &'b str>,
        manifest_declared: &[String],
        listed: &FxHashSet<String>,
    ) -> FxHashMap<String, Vec<String>> {
        let chain = self.node_modules_chain(package_root);
        let declared_here: FxHashSet<&str> = manifest_declared.iter().map(String::as_str).collect();
        let mut hosts_by_peer: FxHashMap<String, Vec<String>> = FxHashMap::default();
        let mut expanded = FxHashSet::default();
        // Push extra seeds before imported packages so `pop()` visits direct
        // imports first and assigns them `SeedOrigin::Imported`.
        let mut queue: Vec<QueuedPackage> = extra_seeds
            .into_iter()
            .map(|name| (name.to_string(), SeedOrigin::Extra, None))
            .chain(
                imported
                    .iter()
                    .map(|name| ((*name).to_string(), SeedOrigin::Imported, None)),
            )
            .collect();
        let mut incomplete = false;

        while let Some((package_name, origin, host)) = queue.pop() {
            if !expanded.insert(package_name.clone()) {
                continue;
            }
            let skip_completeness = self.skips_completeness(&package_name);
            match self.lookup_with_host(&chain, &package_name, host.as_ref()) {
                ManifestLookup::Found(peers, manifest) => {
                    record_expanded_peers(
                        &package_name,
                        &manifest,
                        &peers,
                        listed,
                        &mut queue,
                        &mut hosts_by_peer,
                    );
                }
                ManifestLookup::Unreadable => {
                    incomplete |= !skip_completeness
                        && is_unreadable_manifest_incomplete(
                            origin,
                            &package_name,
                            &declared_here,
                            listed,
                        );
                }
                ManifestLookup::Absent => {
                    incomplete |= !skip_completeness
                        && is_absent_manifest_incomplete(
                            chain.is_empty(),
                            origin,
                            &package_name,
                            &declared_here,
                            listed,
                        );
                }
            }
        }

        if incomplete {
            self.incomplete_manifests
                .write()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(package_root.join("package.json"));
        }

        hosts_by_peer
    }

    fn skips_completeness(&self, package_name: &str) -> bool {
        self.workspace_names.contains(package_name)
            || crate::analyze::is_builtin_module(package_name)
    }

    /// The ancestors of `package_root` that hold a `node_modules` folder,
    /// nearest first, with the lookups of each one.
    fn node_modules_chain<'p>(
        &self,
        package_root: &'p Path,
    ) -> Vec<(&'p Path, Arc<NodeModulesDir>)> {
        fallow_io::audit_snapshot::lookup_ancestors(package_root)
            .filter_map(|base| {
                let known = self
                    .bases
                    .read()
                    .unwrap_or_else(PoisonError::into_inner)
                    .get(base)
                    .cloned();
                let dir = known.unwrap_or_else(|| {
                    let found = NodeModulesDir::index(&base.join("node_modules"));
                    self.bases
                        .write()
                        .unwrap_or_else(PoisonError::into_inner)
                        .entry(base.to_path_buf())
                        .or_insert(found)
                        .clone()
                })?;
                Some((base, dir))
            })
            .collect()
    }

    /// [`Self::lookup_peer_dependencies`], and then beside the package with the
    /// manifest `host` that lists `package_name` as a peer. The isolated layout
    /// of pnpm and Bun links such a peer only there when the project does not
    /// list it.
    fn lookup_with_host(
        &self,
        chain: &[(&Path, Arc<NodeModulesDir>)],
        package_name: &str,
        host: Option<&HostManifest>,
    ) -> ManifestLookup {
        let found = self.lookup_peer_dependencies(chain, package_name);
        let (ManifestLookup::Absent, Some(host)) = (&found, host) else {
            return found;
        };
        if !stays_below_node_modules(package_name) {
            return found;
        }
        let key = (Arc::clone(host), package_name.to_string());
        if let Some(known) = self.beside.get(&key) {
            return known.clone();
        }
        let beside = match PackageJson::load_beside(&self.scope, host, package_name) {
            Some((manifest, Ok(pkg))) => {
                ManifestLookup::Found(installed_peers(&pkg), Arc::from(manifest))
            }
            Some((_, Err(_))) => ManifestLookup::Unreadable,
            None => ManifestLookup::Absent,
        };
        self.beside.insert(key, beside.clone());
        beside
    }

    /// Look up the installed manifest for `package_name` in the nearest
    /// `node_modules` of `chain`.
    fn lookup_peer_dependencies(
        &self,
        chain: &[(&Path, Arc<NodeModulesDir>)],
        package_name: &str,
    ) -> ManifestLookup {
        if !stays_below_node_modules(package_name) {
            return ManifestLookup::Absent;
        }
        for (base, dir) in chain {
            if !dir.may_contain(base, package_name) {
                continue;
            }
            let cached = dir.lookups.get(package_name).map(|found| found.clone());
            let found = cached.unwrap_or_else(|| {
                let found = self.load_installed_manifest(base, package_name);
                dir.lookups.insert(package_name.to_string(), found.clone());
                found
            });
            match found {
                InstalledManifest::Peers(peers) => {
                    let manifest = node_modules_package_json(base, package_name);
                    return ManifestLookup::Found(peers, Arc::from(manifest));
                }
                InstalledManifest::Unreadable => return ManifestLookup::Unreadable,
                InstalledManifest::Absent => {}
            }
        }
        ManifestLookup::Absent
    }

    #[cfg(test)]
    fn peer_dependencies_for(
        &self,
        chain: &[(&Path, Arc<NodeModulesDir>)],
        package_name: &str,
    ) -> Arc<[InstalledPeer]> {
        match self.lookup_peer_dependencies(chain, package_name) {
            ManifestLookup::Found(peers, _) => peers,
            ManifestLookup::Unreadable | ManifestLookup::Absent => Arc::from([]),
        }
    }

    fn load_installed_manifest(&self, base: &Path, package_name: &str) -> InstalledManifest {
        let candidate = node_modules_package_json(base, package_name);
        if !candidate.is_file() {
            return InstalledManifest::Absent;
        }
        match PackageJson::load_in_scope(&self.scope, &candidate) {
            Ok(pkg) => InstalledManifest::Peers(installed_peers(&pkg)),
            Err(_) => InstalledManifest::Unreadable,
        }
    }
}

/// The packages that give `package_name` peer-dependency credit in the
/// unused-dependency check: each one is used, or credited itself, and lists
/// `package_name` as a peer in its installed manifest, required or optional.
///
/// The check runs one closure for the root manifest and one for each
/// workspace, and this function runs the same closures. The root closure
/// starts from every package that the import graph records and looks up the
/// installed manifests from `project_root` and its ancestors. A workspace
/// closure starts from the packages that the files of that workspace import
/// and looks up the installed manifests from the workspace root. In every
/// closure, an optional peer passes credit on only when the root
/// `package.json` or a workspace `package.json` lists it, as in the root and
/// workspace checks. A workspace `package.json` that `ignore_patterns` matches
/// or that does not load does not count and gets no closure, as in those
/// checks. The result is the union of the hosts, sorted, and empty when no
/// closure credits `package_name`.
///
/// `extra_seeds` holds the packages that start the closures although no file
/// imports them, as `peer_closure_seeds` collects them for the check.
pub fn peer_dependency_hosts(
    graph: &ModuleGraph,
    project_root: &Path,
    workspace_roots: &[&Path],
    ignore_patterns: &fallow_config::IgnorePatternSet,
    package_name: &str,
    extra_seeds: &PeerClosureSeeds,
) -> Vec<String> {
    let root_declared = PackageJson::load(&project_root.join("package.json"))
        .map_or_default(|pkg| pkg.all_dependency_names());
    let workspace_manifests: Vec<(&Path, Vec<String>)> = workspace_roots
        .iter()
        .copied()
        .filter_map(|ws_root| {
            let pkg_path = ws_root.join("package.json");
            if is_package_json_ignored_under(&pkg_path, project_root, ignore_patterns) {
                return None;
            }
            let pkg = PackageJson::load(&pkg_path).ok()?;
            Some((ws_root, pkg.all_dependency_names()))
        })
        .collect();
    let listed = closure_listed_names(
        &root_declared,
        workspace_manifests
            .iter()
            .flat_map(|(_, declared)| declared.iter()),
    );
    let workspace_roots: Vec<&Path> = workspace_manifests
        .iter()
        .map(|(ws_root, _)| *ws_root)
        .collect();
    let resolver = PeerDependencyResolver::new(project_root);
    let mut hosts = resolver
        .peer_dependency_closure(
            project_root,
            graph
                .package_usage
                .keys()
                .map(String::as_str)
                .chain(extra_seeds.for_manifest(&project_root.join("package.json"))),
            &listed,
        )
        .remove(package_name)
        .unwrap_or_default();
    let ownership = WorkspaceOwnershipIndex::new(
        graph,
        &workspace_roots,
        &fallow_config::MarkdownSources::default(),
    );
    let used_by_workspace = collect_workspace_used_packages(graph, &workspace_roots, &ownership);
    for ws_root in &workspace_roots {
        if let Some(ws_hosts) = resolver
            .peer_dependency_closure(
                ws_root,
                used_by_workspace
                    .get(ws_root)
                    .into_iter()
                    .flatten()
                    .copied()
                    .chain(extra_seeds.for_manifest(&ws_root.join("package.json"))),
                &listed,
            )
            .remove(package_name)
        {
            hosts.extend(ws_hosts);
        }
    }
    hosts.sort_unstable();
    hosts.dedup();
    hosts
}

/// Names that turn on an optional peer in a peer closure.
///
/// The project has one shared install. The root `package.json` or any
/// workspace `package.json` that lists an optional peer turns it on for that
/// install. Thus the root closure, every workspace closure and
/// [`peer_dependency_hosts`] use the root names together with the names of
/// every workspace manifest that `ignorePatterns` does not hide.
///
/// A manifest lists a name when it declares it in any dependency field, peers
/// included. A package that declares the optional peer of a used package as
/// its own peer expects the consumer to install it, so that peer counts as
/// turned on.
pub(super) fn closure_listed_names<'a>(
    root_declared: &'a [String],
    workspace_declared: impl IntoIterator<Item = &'a String>,
) -> FxHashSet<String> {
    root_declared
        .iter()
        .chain(workspace_declared)
        .cloned()
        .collect()
}

fn installed_peers(pkg: &PackageJson) -> Arc<[InstalledPeer]> {
    pkg.peer_dependency_names()
        .into_iter()
        .map(|name| InstalledPeer {
            optional: pkg.peer_dependency_is_optional(&name),
            name,
        })
        .collect()
}

/// A package that a closure still has to look up: its name, how it entered the
/// closure, and the manifest that lists it as a peer.
type QueuedPackage = (String, SeedOrigin, Option<HostManifest>);

fn record_expanded_peers(
    host: &str,
    manifest: &HostManifest,
    peers: &[InstalledPeer],
    listed: &FxHashSet<String>,
    queue: &mut Vec<QueuedPackage>,
    hosts_by_peer: &mut FxHashMap<String, Vec<String>>,
) {
    for peer in peers {
        if !peer.optional || listed.contains(peer.name.as_str()) {
            let host_manifest = Some(Arc::clone(manifest));
            queue.push((peer.name.clone(), SeedOrigin::ExpandedPeer, host_manifest));
        }
        hosts_by_peer
            .entry(peer.name.clone())
            .or_default()
            .push(host.to_string());
    }
}

fn is_unreadable_manifest_incomplete(
    origin: SeedOrigin,
    package_name: &str,
    declared_here: &FxHashSet<&str>,
    listed: &FxHashSet<String>,
) -> bool {
    origin != SeedOrigin::Extra
        || declared_here.contains(package_name)
        || listed.contains(package_name)
}

fn is_absent_manifest_incomplete(
    chain_empty: bool,
    origin: SeedOrigin,
    package_name: &str,
    declared_here: &FxHashSet<&str>,
    listed: &FxHashSet<String>,
) -> bool {
    if declared_here.contains(package_name) {
        return true;
    }
    if chain_empty {
        return origin == SeedOrigin::Imported
            || (origin == SeedOrigin::Extra && listed.contains(package_name));
    }
    // Every `ExpandedPeer` entry is either a required transitive peer or a
    // listed optional peer; missing its installed manifest leaves its own
    // transitive peers unverified even when it is unlisted in the manifest.
    origin == SeedOrigin::ExpandedPeer
}

/// True when each `/` segment of `package_name` names one directory entry.
///
/// The names come from installed manifests, and [`node_modules_package_json`]
/// pushes each segment. On Windows, a push of `C:\x` or `\\host\share`
/// replaces the path, so a segment with a backslash or a colon is refused on
/// each platform. An npm package name has neither.
fn stays_below_node_modules(package_name: &str) -> bool {
    package_name
        .split('/')
        .all(|segment| !matches!(segment, "" | "." | "..") && !segment.contains(['\\', ':']))
}

fn node_modules_package_json(base: &Path, package_name: &str) -> PathBuf {
    let mut path = base.join("node_modules");
    for segment in package_name.split('/') {
        path.push(segment);
    }
    path.join("package.json")
}

/// The packages that start every peer-dependency closure although no file
/// imports them.
///
/// A package that a script runs, a package that a plugin config names, and a
/// plugin tooling package with evidence of use are in use. Thus their peers
/// get credit, as the peers of an imported package do. Plugin tooling without
/// evidence and catalogue tooling do not start a closure, because the project
/// possibly does not use them.
pub(super) fn peer_closure_shared_seeds(
    plugin_result: &crate::plugins::AggregatedPluginResult,
) -> FxHashSet<&str> {
    plugin_result
        .script_used_packages
        .iter()
        .chain(&plugin_result.referenced_dependencies)
        .map(String::as_str)
        .chain(credited_plugin_tooling(plugin_result))
        .collect()
}

/// The seeds of the peer-dependency closures that the unused-dependency check
/// adds to the imported packages, for the dependency trace.
///
/// The shared seeds come from [`peer_closure_shared_seeds`]. A package that a
/// plugin reads from one `package.json` seeds the closure of that manifest
/// only.
pub fn peer_closure_seeds(
    plugin_result: &crate::plugins::AggregatedPluginResult,
) -> PeerClosureSeeds {
    let mut seeds = PeerClosureSeeds::from_shared(
        peer_closure_shared_seeds(plugin_result)
            .into_iter()
            .map(str::to_string),
    );
    for (manifest, name) in &plugin_result.package_referenced_dependencies {
        seeds.push_manifest_seed(manifest.clone(), name.clone());
    }
    seeds
}

/// The packages that start a peer-dependency closure in addition to the
/// imported packages: the shared seeds and the seeds of one manifest.
pub(super) struct PeerSeedInput<'s, 'a> {
    pub(super) shared: &'s FxHashSet<&'a str>,
    pub(super) manifest: Option<&'s FxHashSet<&'a str>>,
}

impl<'a> PeerSeedInput<'_, 'a> {
    pub(super) fn iter(&self) -> impl Iterator<Item = &'a str> + '_ {
        self.shared
            .iter()
            .chain(self.manifest.into_iter().flatten())
            .copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A package root without `node_modules` skips its own lookup, and the
    /// lookup finds the manifest in an ancestor `node_modules`.
    #[test]
    fn an_installed_manifest_is_found_above_a_package_without_node_modules() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dunce::canonicalize(dir.path()).expect("canonical temp dir");
        let package_root = root.join("packages/app");
        let installed = root.join("node_modules/@scope/lib");
        std::fs::create_dir_all(&package_root).expect("create package");
        std::fs::create_dir_all(&installed).expect("create installed package");
        std::fs::write(
            installed.join("package.json"),
            r#"{"name":"@scope/lib","peerDependencies":{"react":"*"}}"#,
        )
        .expect("write manifest");

        let resolver = PeerDependencyResolver::new(&root);
        let chain = resolver.node_modules_chain(&package_root);
        assert_eq!(chain.first().map(|(base, _)| *base), Some(root.as_path()));
        assert!(resolver.peer_dependencies_for(&chain, "absent").is_empty());
        let peers = resolver.peer_dependencies_for(&chain, "@scope/lib");
        assert_eq!(
            peers
                .iter()
                .map(|peer| peer.name.as_str())
                .collect::<Vec<_>>(),
            ["react"]
        );
    }

    /// Two package roots that walk to the same `node_modules` share one
    /// lookup: the second root gets the cached peers and does not read the
    /// manifest again.
    #[test]
    fn package_roots_share_the_lookup_of_one_node_modules() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dunce::canonicalize(dir.path()).expect("canonical temp dir");
        let first = root.join("packages/a");
        let second = root.join("packages/b");
        let installed = root.join("node_modules/lib");
        for path in [&first, &second, &installed] {
            std::fs::create_dir_all(path).expect("create folder");
        }
        std::fs::write(
            installed.join("package.json"),
            r#"{"name":"lib","peerDependencies":{"react":"*"}}"#,
        )
        .expect("write manifest");

        let resolver = PeerDependencyResolver::new(&root);
        let listed = FxHashSet::default();
        let first_hosts = resolver.peer_dependency_closure(&first, ["lib"], &listed);
        std::fs::remove_file(installed.join("package.json")).expect("remove manifest");
        let second_hosts = resolver.peer_dependency_closure(&second, ["lib"], &listed);

        assert_eq!(first_hosts.get("react"), Some(&vec!["lib".to_string()]));
        assert_eq!(second_hosts, first_hosts);
    }

    /// A nearer manifest that does not load stops the lookup with no peers.
    /// The lookup does not go on to the manifest in a farther `node_modules`.
    #[test]
    fn a_nearer_manifest_that_does_not_load_gives_no_peers() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dunce::canonicalize(dir.path()).expect("canonical temp dir");
        let package_root = root.join("packages/app");
        let near = package_root.join("node_modules/lib");
        let far = root.join("node_modules/lib");
        for path in [&near, &far] {
            std::fs::create_dir_all(path).expect("create installed package");
        }
        std::fs::write(near.join("package.json"), "{ not json").expect("write manifest");
        std::fs::write(
            far.join("package.json"),
            r#"{"name":"lib","peerDependencies":{"react":"*"}}"#,
        )
        .expect("write manifest");

        let resolver = PeerDependencyResolver::new(&root);
        let hosts = resolver.peer_dependency_closure(&package_root, ["lib"], &FxHashSet::default());

        assert!(hosts.is_empty());
    }

    /// Issue #8134: `virtualStoreType: global` links each package to a pnpm
    /// store outside the project.
    #[cfg(unix)]
    #[test]
    fn a_global_virtual_store_link_gives_peer_credit() {
        let dir = tempfile::tempdir().expect("temp dir");
        let outer = dunce::canonicalize(dir.path()).expect("canonical temp dir");
        let root = outer.join("project");
        let package_root = root.join("packages/app");
        let store = outer.join("store/v11");
        std::fs::create_dir_all(store.join("files")).expect("create store");
        std::fs::write(store.join("index.db"), "").expect("write store index");
        let install = |holder: &Path, target: &Path, name: &str, peers: &str| {
            std::fs::create_dir_all(target).expect("create package");
            let manifest = format!(r#"{{"name":"{name}","peerDependencies":{peers}}}"#);
            std::fs::write(target.join("package.json"), manifest).expect("write manifest");
            let link = holder.join("node_modules").join(name);
            std::fs::create_dir_all(link.parent().expect("parent")).expect("create parent");
            std::os::unix::fs::symlink(target, link).expect("link package");
        };
        let stored = |entry: &str, name: &str| {
            store.join(format!(
                "links/{entry}/0123456789abcdef0123456789abcdef/node_modules/{name}"
            ))
        };
        let scoped = stored("@scope/ui/1.0.0", "@scope/ui");
        install(&package_root, &scoped, "@scope/ui", r#"{"react-dom":"*"}"#);
        let react_dom = stored("@/react-dom/19.0.0", "react-dom");
        install(&root, &react_dom, "react-dom", r#"{"react":"*"}"#);
        install(&root, &stored("@/react/19.0.0", "react"), "react", "{}");
        let elsewhere = outer.join("elsewhere");
        install(&root, &elsewhere, "outside", r#"{"unrelated":"*"}"#);

        let resolver = PeerDependencyResolver::new(&root);
        let check = |imported: &'static str| {
            resolver.peer_dependency_closure_checked(
                &package_root,
                &std::iter::once(imported).collect(),
                std::iter::empty(),
                &[],
                &FxHashSet::default(),
            )
        };
        let hosts = check("@scope/ui");
        assert_eq!(hosts.get("react-dom"), Some(&vec!["@scope/ui".to_string()]));
        assert_eq!(hosts.get("react"), Some(&vec!["react-dom".to_string()]));
        assert!(
            resolver
                .incomplete_manifests
                .read()
                .expect("lock")
                .is_empty()
        );

        assert!(check("outside").is_empty());
        assert!(!resolver.into_incomplete_manifests().is_empty());
    }

    /// The isolated layout of pnpm and Bun links a peer that the project does
    /// not list only beside the packages that need it.
    #[cfg(unix)]
    #[test]
    fn a_peer_beside_its_host_completes_the_closure() {
        let dir = tempfile::tempdir().expect("temp dir");
        let outer = dunce::canonicalize(dir.path()).expect("canonical temp dir");
        let root = outer.join("project");
        let modules = root.join("node_modules");
        let install = |entry: &str, name: &str, peers: &str| {
            let package = modules.join(".pnpm").join(entry).join("node_modules");
            let package = package.join(name);
            std::fs::create_dir_all(&package).expect("create package");
            let manifest = format!(r#"{{"name":"{name}","peerDependencies":{peers}}}"#);
            std::fs::write(package.join("package.json"), manifest).expect("write manifest");
            package
        };
        let link = |target: &Path, link: &Path| {
            std::fs::create_dir_all(link.parent().expect("parent")).expect("create parent");
            std::os::unix::fs::symlink(target, link).expect("link package");
        };
        let chart = install("chart@1.0.0", "chart", r#"{"@scope/is":"*"}"#);
        let is = install("@scope+is@1.0.0", "@scope/is", r#"{"theme":"*"}"#);
        let theme = install("theme@1.0.0", "theme", r#"{"listed":"*"}"#);
        let listed = install("listed@1.0.0", "listed", "{}");
        link(&chart, &modules.join("chart"));
        link(&listed, &modules.join("listed"));
        link(&is, &chart.with_file_name("@scope").join("is"));
        let beside_is = modules.join(".pnpm/@scope+is@1.0.0/node_modules/theme");
        link(&theme, &beside_is);

        let check = || {
            let resolver = PeerDependencyResolver::new(&root);
            let hosts = resolver.peer_dependency_closure_checked(
                &root,
                &std::iter::once("chart").collect(),
                std::iter::empty(),
                &[],
                &FxHashSet::default(),
            );
            let unchecked =
                resolver.peer_dependency_closure(&root, ["chart"], &FxHashSet::default());
            assert_eq!(hosts, unchecked);
            let is_complete = resolver.into_incomplete_manifests().is_empty();
            (hosts.contains_key("listed"), is_complete)
        };
        assert_eq!(check(), (true, true));

        // A peer that is not installed, and one that is outside the project.
        std::fs::remove_file(&beside_is).expect("remove link");
        assert_eq!(check(), (false, false));
        let outside = outer.join("theme");
        std::fs::rename(&theme, &outside).expect("move package");
        link(&outside, &beside_is);
        assert_eq!(check(), (false, false));
    }

    /// A `node_modules` directory above the resolved root is not an install of
    /// the project.
    #[cfg(unix)]
    #[test]
    fn a_workspace_host_does_not_lead_the_lookup_above_the_project() {
        let dir = tempfile::tempdir().expect("temp dir");
        let outer = dunce::canonicalize(dir.path()).expect("canonical temp dir");
        let resolved_root = outer.join("real/node_modules/project");
        let member = resolved_root.join("packages/ui");
        std::fs::create_dir_all(&member).expect("create member");
        std::fs::create_dir_all(resolved_root.join("node_modules")).expect("create node_modules");
        for (package, peer) in [(&member, "project"), (&resolved_root, "leak")] {
            let manifest = format!(r#"{{"peerDependencies":{{"{peer}":"*"}}}}"#);
            std::fs::write(package.join("package.json"), manifest).expect("write manifest");
        }
        std::os::unix::fs::symlink(&member, resolved_root.join("node_modules/ui"))
            .expect("link member");
        let root = outer.join("project");
        std::os::unix::fs::symlink(&resolved_root, &root).expect("link root");

        let hosts = PeerDependencyResolver::new(&root).peer_dependency_closure(
            &root,
            ["ui"],
            &FxHashSet::default(),
        );
        assert_eq!(hosts.keys().collect::<Vec<_>>(), ["project"]);
    }

    #[test]
    fn a_peer_name_does_not_lead_the_lookup_out_of_node_modules() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dunce::canonicalize(dir.path()).expect("canonical temp dir");
        for (path, manifest) in [
            (
                "project/node_modules/host",
                r#"{"peerDependencies":{"../../secret":"*","peer":"*"}}"#,
            ),
            (
                "project/node_modules/peer",
                r#"{"peerDependencies":{"inside":"*"}}"#,
            ),
            ("secret", r#"{"peerDependencies":{"outside":"*"}}"#),
        ] {
            let package = root.join(path);
            std::fs::create_dir_all(&package).expect("create package");
            std::fs::write(package.join("package.json"), manifest).expect("write manifest");
        }

        let project = root.join("project");
        let hosts = PeerDependencyResolver::new(&project).peer_dependency_closure(
            &project,
            ["host"],
            &FxHashSet::default(),
        );
        assert!(hosts.contains_key("inside"));
        assert!(!hosts.contains_key("outside"));

        for name in ["lib", "@scope/lib"] {
            assert!(stays_below_node_modules(name), "{name}");
        }
        for name in ["", "/lib", "a/../b", "a/C:\\x", "a/\\\\host\\share", "C:x"] {
            assert!(!stays_below_node_modules(name), "{name}");
        }
    }

    #[test]
    fn checked_closure_records_manifest_when_node_modules_is_missing_for_used_package() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dunce::canonicalize(dir.path()).expect("canonical temp dir");
        let resolver = PeerDependencyResolver::new(&root);
        let imported: FxHashSet<&str> = std::iter::once("rollup-plugin-esbuild").collect();
        let declared = vec!["rollup-plugin-esbuild".to_string(), "esbuild".to_string()];
        let listed: FxHashSet<String> = declared.iter().cloned().collect();

        let hosts = resolver.peer_dependency_closure_checked(
            &root,
            &imported,
            std::iter::empty(),
            &declared,
            &listed,
        );
        assert!(hosts.is_empty());
        assert!(
            resolver
                .into_incomplete_manifests()
                .contains(&root.join("package.json"))
        );
    }

    #[test]
    fn checked_closure_is_complete_when_used_manifests_are_installed_or_no_packages_are_used() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dunce::canonicalize(dir.path()).expect("canonical temp dir");

        // No used packages: peer closure is complete even without node_modules.
        let empty_resolver = PeerDependencyResolver::new(&root);
        let declared = vec!["unused-only".to_string()];
        let listed: FxHashSet<String> = declared.iter().cloned().collect();
        empty_resolver.peer_dependency_closure_checked(
            &root,
            &FxHashSet::default(),
            ["undeclared-plugin-tool"],
            &declared,
            &listed,
        );
        assert!(empty_resolver.into_incomplete_manifests().is_empty());

        // Installed manifests for used package and its required peer: complete.
        for (pkg, json) in [
            (
                "rollup-plugin-esbuild",
                r#"{"name":"rollup-plugin-esbuild","peerDependencies":{"esbuild":"*"}}"#,
            ),
            ("esbuild", r#"{"name":"esbuild"}"#),
        ] {
            let pkg_dir = root.join("node_modules").join(pkg);
            std::fs::create_dir_all(&pkg_dir).expect("create package dir");
            std::fs::write(pkg_dir.join("package.json"), json).expect("write manifest");
        }
        let installed_resolver = PeerDependencyResolver::new(&root);
        let imported: FxHashSet<&str> = std::iter::once("rollup-plugin-esbuild").collect();
        let declared = vec![
            "rollup-plugin-esbuild".to_string(),
            "esbuild".to_string(),
            "unused-control".to_string(),
        ];
        let listed: FxHashSet<String> = declared.iter().cloned().collect();
        let hosts = installed_resolver.peer_dependency_closure_checked(
            &root,
            &imported,
            ["undeclared-plugin-tool"],
            &declared,
            &listed,
        );
        assert_eq!(
            hosts.get("esbuild"),
            Some(&vec!["rollup-plugin-esbuild".to_string()])
        );
        assert!(installed_resolver.into_incomplete_manifests().is_empty());
    }

    #[test]
    fn checked_closure_marks_unreadable_manifest_incomplete_and_skips_workspace_names() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dunce::canonicalize(dir.path()).expect("canonical temp dir");
        let lib_dir = root.join("node_modules/lib");
        std::fs::create_dir_all(&lib_dir).expect("create lib dir");
        std::fs::write(lib_dir.join("package.json"), "{ invalid json").expect("write bad manifest");

        let resolver = PeerDependencyResolver::new(&root);
        let imported: FxHashSet<&str> = std::iter::once("lib").collect();
        let declared = vec!["lib".to_string()];
        let listed: FxHashSet<String> = declared.iter().cloned().collect();
        resolver.peer_dependency_closure_checked(
            &root,
            &imported,
            std::iter::empty(),
            &declared,
            &listed,
        );
        assert!(
            resolver
                .into_incomplete_manifests()
                .contains(&root.join("package.json"))
        );

        let ws_resolver = PeerDependencyResolver::with_workspace_names(
            &root,
            std::iter::once("@repo/shared".to_string()).collect(),
        );
        let ws_imported: FxHashSet<&str> = std::iter::once("@repo/shared").collect();
        let ws_declared = vec!["@repo/shared".to_string()];
        let ws_listed: FxHashSet<String> = ws_declared.iter().cloned().collect();
        ws_resolver.peer_dependency_closure_checked(
            &root,
            &ws_imported,
            std::iter::empty(),
            &ws_declared,
            &ws_listed,
        );
        assert!(ws_resolver.into_incomplete_manifests().is_empty());
    }

    #[test]
    fn checked_closure_marks_unlisted_missing_required_transitive_peer_incomplete() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dunce::canonicalize(dir.path()).expect("canonical temp dir");
        let host_dir = root.join("node_modules/host");
        std::fs::create_dir_all(&host_dir).expect("create host dir");
        std::fs::write(
            host_dir.join("package.json"),
            r#"{"name":"host","peerDependencies":{"req-mid":"*"}}"#,
        )
        .expect("write host manifest");

        // `req-mid` is an unlisted required peer of `host` and its manifest is
        // absent from `node_modules`, so `req-mid`'s own peers (`leaf-d`) are unknown.
        let resolver = PeerDependencyResolver::new(&root);
        let imported: FxHashSet<&str> = std::iter::once("host").collect();
        let declared = vec!["host".to_string(), "leaf-d".to_string()];
        let listed: FxHashSet<String> = declared.iter().cloned().collect();
        resolver.peer_dependency_closure_checked(
            &root,
            &imported,
            std::iter::empty(),
            &declared,
            &listed,
        );
        assert!(
            resolver
                .into_incomplete_manifests()
                .contains(&root.join("package.json"))
        );
    }
}
