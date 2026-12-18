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
    WorkspaceOwnershipIndex, collect_workspace_used_packages, credited_plugin_tooling,
    is_package_json_ignored_under,
};

/// Looks up the `peerDependencies` of installed packages for peer closures.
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
    /// The project scope base that an installed manifest must resolve in.
    scope: PathBuf,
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
    /// The `package.json` exists. The lookup stops here. A manifest that does
    /// not load gives no peers.
    Peers(Arc<[InstalledPeer]>),
}

/// One entry of an installed package's `peerDependencies`.
struct InstalledPeer {
    name: String,
    /// `peerDependenciesMeta.<name>.optional` is set.
    optional: bool,
}

impl PeerDependencyResolver {
    /// A resolver for the project at `project_root`. An installed manifest
    /// must resolve inside the scope base of that root (see
    /// [`fallow_config::project_scope_base`]), so a pnpm or Bun store link
    /// of a workspace package into the root store loads.
    pub(super) fn new(project_root: &Path) -> Self {
        Self {
            bases: RwLock::new(FxHashMap::default()),
            scope: fallow_config::project_scope_base(project_root),
        }
    }

    /// Every package that a seed package lists in `peerDependencies`, directly
    /// or through another credited peer, mapped to the packages that list it.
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
        let mut queue: Vec<String> = seeds.into_iter().map(str::to_string).collect();

        while let Some(package_name) = queue.pop() {
            if !expanded.insert(package_name.clone()) {
                continue;
            }

            for peer in self.peer_dependencies_for(&chain, &package_name).iter() {
                if !peer.optional || listed.contains(peer.name.as_str()) {
                    queue.push(peer.name.clone());
                }
                hosts_by_peer
                    .entry(peer.name.clone())
                    .or_default()
                    .push(package_name.clone());
            }
        }

        hosts_by_peer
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

    /// The peers of the manifest that the nearest `node_modules` of `chain`
    /// holds for `package_name`, or none when no folder holds one.
    fn peer_dependencies_for(
        &self,
        chain: &[(&Path, Arc<NodeModulesDir>)],
        package_name: &str,
    ) -> Arc<[InstalledPeer]> {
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
            if let InstalledManifest::Peers(peers) = found {
                return peers;
            }
        }
        Arc::from([])
    }

    fn load_installed_manifest(&self, base: &Path, package_name: &str) -> InstalledManifest {
        let candidate = node_modules_package_json(base, package_name);
        if !candidate.is_file() {
            return InstalledManifest::Absent;
        }
        let peers = PackageJson::load_in_scope(&self.scope, &candidate)
            .map(|pkg| {
                pkg.peer_dependency_names()
                    .into_iter()
                    .map(|name| InstalledPeer {
                        optional: pkg.peer_dependency_is_optional(&name),
                        name,
                    })
                    .collect()
            })
            .unwrap_or_default();
        InstalledManifest::Peers(peers)
    }
}

/// The packages that give `package_name` peer-dependency credit in the
/// unused-dependency check: each one is used, or credited itself, and lists
/// `package_name` in its installed `peerDependencies`, required or optional.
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
        .map(|pkg| pkg.all_dependency_names())
        .unwrap_or_default();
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
    let ownership = WorkspaceOwnershipIndex::new(graph, &workspace_roots);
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
}
