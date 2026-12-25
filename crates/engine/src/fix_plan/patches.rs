//! The dependencies that a pnpm patch needs.
//!
//! `pnpm install` stops when an entry of `patchedDependencies` has no
//! installed package. The patched package can be a dependency of the removed
//! package, or have another name because of an alias, a catalog or an
//! override. `pnpm-lock.yaml` records what pnpm installed and which patch it
//! applied, so it decides when it has the patched package. Without it, the
//! names in `package.json` decide. The fix keeps a dependency when the patch
//! has a version range and the lockfile does not record the patch.

use std::path::{Component, Path, PathBuf};

use fallow_config::yaml::{self, YamlNode};
use fallow_config::{
    InstallReferences, ManifestPatternMatcher, PatchedDependency, is_nested_project,
};
use fallow_io::read_guard::read_to_string_inside;
use rustc_hash::{FxHashMap, FxHashSet};

/// The largest lockfile that the fix reads.
const MAX_LOCKFILE_BYTES: u64 = 128 * 1024 * 1024;

/// The top-level sections of the lockfile that the fix reads.
const LOCKFILE_SECTIONS: [&str; 3] = ["importers:", "patchedDependencies:", "snapshots:"];

/// The sections of an importer that a removal can change.
const DEPENDENCY_SECTIONS: [&str; 3] = ["dependencies", "devDependencies", "optionalDependencies"];

/// One dependency that the fix removes.
#[derive(Debug, Clone, Copy)]
pub(super) struct Removal<'a> {
    /// The directory of the `package.json`.
    pub(super) package_dir: &'a Path,
    pub(super) section: &'a str,
    pub(super) name: &'a str,
}

/// The patches and the lockfile that apply to one `package.json`.
struct Project {
    patches: Vec<PatchedDependency>,
    /// The directory of the settings that hold the patches.
    settings_dir: PathBuf,
    /// The directory of the `pnpm-lock.yaml`.
    lock_dir: Option<PathBuf>,
}

/// The patches of every project that a fix changes.
pub(super) struct Patches {
    projects: FxHashMap<PathBuf, Project>,
    locks: FxHashMap<PathBuf, LockGraph>,
}

/// The patch that keeps a dependency.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct NeededPatch {
    /// The key in `patchedDependencies`.
    pub(super) key: String,
    /// The file that holds the entry.
    pub(super) file: PathBuf,
}

impl Patches {
    /// Read the patches and lockfiles for the packages that `removals` change.
    pub(super) fn read(root: &Path, removals: &[Removal<'_>]) -> Self {
        let mut projects: FxHashMap<PathBuf, Project> = FxHashMap::default();
        let mut removed: FxHashMap<PathBuf, FxHashSet<Edge>> = FxHashMap::default();
        for removal in removals {
            if !projects.contains_key(removal.package_dir) {
                projects.insert(
                    removal.package_dir.to_path_buf(),
                    Project::read(root, removal.package_dir),
                );
            }
            let project = &projects[removal.package_dir];
            if let Some(lock_dir) = &project.lock_dir
                && !project.patches.is_empty()
            {
                removed
                    .entry(lock_dir.clone())
                    .or_default()
                    .insert(Edge::new(lock_dir, removal));
            }
        }
        let locks = removed
            .into_iter()
            .map(|(lock_dir, removed)| {
                let graph = LockGraph::read(&lock_dir, &removed);
                (lock_dir, graph)
            })
            .collect();
        Self { projects, locks }
    }

    /// The patch that has no package without the dependency of `removal`.
    /// `specifier` is the version that `package.json` declares.
    pub(super) fn needing(
        &self,
        removal: &Removal<'_>,
        specifier: Option<&str>,
    ) -> Option<NeededPatch> {
        let project = self.projects.get(removal.package_dir)?;
        if project.patches.is_empty() {
            return None;
        }
        let lock = project.lock_dir.as_ref().and_then(|dir| {
            let graph = self.locks.get(dir)?;
            Some((graph, graph.only_from(&Edge::new(dir, removal))))
        });
        project
            .patches
            .iter()
            .find(|patch| {
                lock.as_ref()
                    .and_then(|(graph, dropped)| graph.needs(patch, dropped))
                    .unwrap_or_else(|| names_dependency(patch, removal.name, specifier))
            })
            .map(|patch| NeededPatch {
                key: patch.key.clone(),
                file: project.settings_dir.join(&patch.file),
            })
    }
}

impl Project {
    /// Read the patches and find the lockfile of `package_dir`.
    ///
    /// The nearest `pnpm-workspace.yaml` in or above the package holds the
    /// settings. A directory in between that is a project of its own, for
    /// example with its own lockfile, uses only its own settings, unless the
    /// workspace declares it. The search stops at the root of the Git
    /// repository, or at `root` outside a repository.
    fn read(root: &Path, package_dir: &Path) -> Self {
        let last = package_dir
            .ancestors()
            .find(|dir| dir.join(".git").exists())
            .unwrap_or(root);
        let mut nested = None;
        let mut workspace = None;
        for dir in package_dir.ancestors() {
            if dir.join("pnpm-workspace.yaml").is_file() {
                workspace = Some(dir);
                break;
            }
            if nested.is_none() && is_nested_project(dir) {
                nested = Some(dir);
            }
            if dir == last {
                break;
            }
        }
        let settings_dir = match (nested, workspace) {
            (Some(nested), Some(workspace))
                if ManifestPatternMatcher::load(workspace).declares(workspace, nested) =>
            {
                workspace
            }
            (Some(own), _) | (None, Some(own)) => own,
            (None, None) => package_dir,
        };
        Self {
            patches: InstallReferences::read(settings_dir).patches,
            settings_dir: settings_dir.to_path_buf(),
            lock_dir: [package_dir, settings_dir]
                .into_iter()
                .find(|dir| dir.join("pnpm-lock.yaml").is_file())
                .map(Path::to_path_buf),
        }
    }
}

/// One declared dependency of an importer in `pnpm-lock.yaml`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Edge {
    /// The path from the lockfile to the package, `.` for the same directory.
    importer: String,
    section: String,
    name: String,
}

impl Edge {
    fn new(lock_dir: &Path, removal: &Removal<'_>) -> Self {
        let relative = removal
            .package_dir
            .strip_prefix(lock_dir)
            .unwrap_or(removal.package_dir);
        let parts: Vec<_> = relative
            .components()
            .filter_map(|component| match component {
                Component::Normal(part) => part.to_str(),
                _ => None,
            })
            .collect();
        Self {
            importer: if parts.is_empty() {
                ".".to_owned()
            } else {
                parts.join("/")
            },
            section: removal.section.to_owned(),
            name: removal.name.to_owned(),
        }
    }
}

/// The installed packages of a `pnpm-lock.yaml` with lockfile version 9. A
/// package is its index in `keys`.
#[derive(Debug, Default)]
struct LockGraph {
    /// The key of each package, for example `is-odd@3.0.1(patch_hash=abc)`.
    keys: Vec<String>,
    /// The packages that each package depends on.
    dependencies: Vec<Vec<usize>>,
    /// The package that each declared dependency installs.
    roots: Vec<(Edge, usize)>,
    /// The hash of each patch that pnpm applied, by its key.
    patch_hashes: FxHashMap<String, String>,
    /// The packages that pnpm installed.
    before: Vec<bool>,
    /// The packages that stay when the fix removes every planned dependency.
    after: Vec<bool>,
}

/// If a patch applies to an installed package.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Applies {
    Yes,
    No,
    /// The patch has a version range, and the lockfile has no hash for it.
    Unknown,
}

impl LockGraph {
    /// A lockfile that is missing or that has another format gives an empty
    /// graph. `removed` has the dependencies that the fix removes.
    fn read(lock_dir: &Path, removed: &FxHashSet<Edge>) -> Self {
        read_to_string_inside(lock_dir, Path::new("pnpm-lock.yaml"), MAX_LOCKFILE_BYTES)
            .map(|source| Self::parse(&source, removed))
            .unwrap_or_default()
    }

    fn parse(source: &str, removed: &FxHashSet<Edge>) -> Self {
        let mut graph = Self::default();
        let mut indexes = FxHashMap::default();
        for document in yaml::parse_documents(&used_sections(source)).unwrap_or_default() {
            let root = document.root();
            graph.add_patches(root);
            graph.add_importers(root, &mut indexes);
            graph.add_snapshots(root, &mut indexes);
        }
        graph.before = graph.installed(|_| true);
        graph.after = graph.installed(|edge| !removed.contains(edge));
        graph
    }

    fn add_patches(&mut self, root: YamlNode<'_>) {
        for (key, patch) in entries(root.get("patchedDependencies")) {
            // pnpm 9 writes a mapping with the hash and the path.
            if let Some(hash) = patch.get("hash").unwrap_or(patch).scalar_text() {
                self.patch_hashes.insert(key.to_owned(), hash.to_owned());
            }
        }
    }

    fn add_importers(&mut self, root: YamlNode<'_>, indexes: &mut FxHashMap<String, usize>) {
        for (importer, sections) in entries(root.get("importers")) {
            for section in DEPENDENCY_SECTIONS {
                for (name, resolved) in entries(sections.get(section)) {
                    let version = resolved.get("version").and_then(YamlNode::scalar_text);
                    let Some(key) = version.and_then(|version| package_key(name, version)) else {
                        continue;
                    };
                    let edge = Edge {
                        importer: importer.to_owned(),
                        section: section.to_owned(),
                        name: name.to_owned(),
                    };
                    let package = self.index_of(indexes, key);
                    self.roots.push((edge, package));
                }
            }
        }
    }

    fn add_snapshots(&mut self, root: YamlNode<'_>, indexes: &mut FxHashMap<String, usize>) {
        for (key, snapshot) in entries(root.get("snapshots")) {
            let package = self.index_of(indexes, key.to_owned());
            let keys: Vec<String> = ["dependencies", "optionalDependencies"]
                .into_iter()
                .flat_map(|section| entries(snapshot.get(section)))
                .filter_map(|(name, version)| package_key(name, version.scalar_text()?))
                .collect();
            for key in keys {
                let dependency = self.index_of(indexes, key);
                self.dependencies[package].push(dependency);
            }
        }
    }

    fn index_of(&mut self, indexes: &mut FxHashMap<String, usize>, key: String) -> usize {
        if let Some(&index) = indexes.get(&key) {
            return index;
        }
        let index = self.keys.len();
        self.keys.push(key.clone());
        self.dependencies.push(Vec::new());
        indexes.insert(key, index);
        index
    }

    /// The packages that pnpm installs for the declarations that `declared`
    /// accepts.
    fn installed(&self, declared: impl Fn(&Edge) -> bool) -> Vec<bool> {
        let mut found = vec![false; self.keys.len()];
        self.visit(&mut found, declared);
        found
    }

    /// The packages that only `edge` installs when the fix removes every other
    /// planned dependency.
    fn only_from(&self, edge: &Edge) -> Vec<usize> {
        self.visit(&mut self.after.clone(), |declared| declared == edge)
    }

    /// Mark each package that the accepted declarations install in `found`,
    /// and return the packages that had no mark.
    fn visit(&self, found: &mut [bool], declared: impl Fn(&Edge) -> bool) -> Vec<usize> {
        let mut added = Vec::new();
        let mut queue: Vec<usize> = self
            .roots
            .iter()
            .filter(|(edge, _)| declared(edge))
            .map(|(_, package)| *package)
            .collect();
        while let Some(package) = queue.pop() {
            if !std::mem::replace(&mut found[package], true) {
                added.push(package);
                queue.extend(&self.dependencies[package]);
            }
        }
        added
    }

    /// True when `patch` has no package without the packages `dropped`, or
    /// `None` when no installed package can have the patch.
    fn needs(&self, patch: &PatchedDependency, dropped: &[usize]) -> Option<bool> {
        let hash = self.patch_hashes.get(&patch.key).map(String::as_str);
        let mut known = false;
        let mut stays = false;
        for (package, key) in self.keys.iter().enumerate() {
            if self.before[package] {
                let applies = patch_applies(patch, hash, key);
                known |= applies != Applies::No;
                stays |= applies == Applies::Yes && self.after[package];
            }
        }
        known.then(|| {
            !stays
                && dropped
                    .iter()
                    .any(|&package| patch_applies(patch, hash, &self.keys[package]) != Applies::No)
        })
    }
}

/// The parts of a lockfile that the fix reads. The `packages` section has no
/// dependency edges and is a large part of the file, so the parser does not
/// get it. pnpm writes each section in block style from column 0.
fn used_sections(source: &str) -> String {
    let mut used = String::with_capacity(source.len() / 2);
    let mut keeps = true;
    for line in source.split_inclusive('\n') {
        if line.starts_with(|first: char| first.is_ascii_alphabetic()) {
            keeps = LOCKFILE_SECTIONS
                .iter()
                .any(|section| line.starts_with(section));
        } else if line.starts_with("---") {
            keeps = true;
        }
        if keeps {
            used.push_str(line);
        }
    }
    used
}

/// The entries of a mapping node, by their text keys.
fn entries(node: Option<YamlNode<'_>>) -> Vec<(&str, YamlNode<'_>)> {
    node.and_then(YamlNode::as_mapping)
        .map(|mapping| {
            mapping
                .iter()
                .filter_map(|(key, value)| Some((key.scalar_text()?, value)))
                .collect()
        })
        .unwrap_or_default()
}

/// The key in `snapshots` for a dependency on `name` with `version`. The
/// version of an alias is a key itself, for example `is-odd@3.0.1`. A linked
/// workspace package has no key.
fn package_key(name: &str, version: &str) -> Option<String> {
    if version.starts_with("link:") {
        return None;
    }
    let is_key = version.starts_with('@')
        || version.find('@').is_some_and(|at| {
            let is_before = |mark| version.find(mark).is_none_or(|position| at < position);
            is_before('(') && is_before(':')
        });
    Some(if is_key {
        version.to_owned()
    } else {
        format!("{name}@{version}")
    })
}

/// True when `version` names one version and not a range.
fn is_exact(version: &str) -> bool {
    let core = version.split(['-', '+']).next().unwrap_or_default();
    core.split('.').count() == 3
        && core
            .split('.')
            .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
        && version
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+'))
}

/// If the patch applies to the package `key`, for example
/// `is-odd@3.0.1(patch_hash=abc)`. `hash` is the hash of the patch in the
/// lockfile. pnpm writes it in the key of each package with the patch.
fn patch_applies(patch: &PatchedDependency, hash: Option<&str>, key: &str) -> Applies {
    let (package, suffix) = key.split_at(key.find('(').unwrap_or(key.len()));
    let Some((name, version)) = fallow_config::split_pkg_and_selector(package) else {
        return Applies::No;
    };
    if name != patch.package_name {
        return Applies::No;
    }
    let applies = match (hash, patch.version.as_deref()) {
        (Some(hash), _) => suffix
            .strip_prefix("(patch_hash=")
            .and_then(|rest| rest.split(')').next())
            .is_some_and(|applied| applied == hash),
        (None, None) => true,
        (None, Some(patched)) if is_exact(patched) => version.as_deref() == Some(patched),
        (None, Some(_)) => return Applies::Unknown,
    };
    if applies { Applies::Yes } else { Applies::No }
}

/// True when the declaration of `name` in `package.json` can install the
/// patched package. The target of an `npm:` alias is the installed package.
fn names_dependency(patch: &PatchedDependency, name: &str, specifier: Option<&str>) -> bool {
    let alias = specifier
        .and_then(|specifier| specifier.strip_prefix("npm:"))
        .and_then(fallow_config::split_pkg_and_selector);
    let (installed, version) = match &alias {
        Some((target, version)) => (target.as_str(), version.as_deref()),
        None => (name, specifier),
    };
    installed == patch.package_name
        && match (patch.version.as_deref(), version) {
            (Some(patched), Some(declared)) if is_exact(patched) && is_exact(declared) => {
                patched == declared
            }
            _ => true,
        }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOCK: &str = "lockfileVersion: '9.0'
importers:
  .:
    dependencies:
      odd:
        specifier: 'catalog:'
        version: is-odd@3.0.1(patch_hash=abc)
      parent:
        specifier: ^1.0.0
        version: 1.0.0
      other:
        specifier: ^1.0.0
        version: 1.0.0
  packages/app:
    devDependencies:
      parent:
        specifier: ^1.0.0
        version: 1.0.0
      root:
        specifier: workspace:*
        version: link:../..
snapshots:
  is-odd@3.0.1(patch_hash=abc):
    dependencies:
      is-number: 6.0.0
  is-number@6.0.0: {}
  other@1.0.0: {}
  parent@1.0.0:
    dependencies:
      '@scope/deep': 2.0.0(peer@1.0.0)
  '@scope/deep@2.0.0(peer@1.0.0)': {}
";

    /// The names that a patch keeps when the fix removes `removals`, each a
    /// directory, a section and a name.
    fn kept(patch: &str, lock: Option<&str>, removals: &[(&str, &str, &str)]) -> Vec<String> {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("packages/app")).unwrap();
        std::fs::write(
            root.join("pnpm-workspace.yaml"),
            format!("patchedDependencies:\n  '{patch}': p.patch\n"),
        )
        .unwrap();
        if let Some(lock) = lock {
            std::fs::write(root.join("pnpm-lock.yaml"), lock).unwrap();
        }
        let dirs: Vec<PathBuf> = removals
            .iter()
            .map(|(path, _, _)| {
                if path.is_empty() {
                    root.to_path_buf()
                } else {
                    root.join(path)
                }
            })
            .collect();
        let removals: Vec<Removal<'_>> = removals
            .iter()
            .zip(&dirs)
            .map(|((_, section, name), package_dir)| Removal {
                package_dir,
                section,
                name,
            })
            .collect();
        let patches = Patches::read(root, &removals);
        removals
            .iter()
            .filter(|removal| patches.needing(removal, Some("^1.0.0")).is_some())
            .map(|removal| removal.name.to_owned())
            .collect()
    }

    const ODD: (&str, &str, &str) = ("", "dependencies", "odd");
    const PARENT: (&str, &str, &str) = ("", "dependencies", "parent");
    const OTHER: (&str, &str, &str) = ("", "dependencies", "other");
    const APP_PARENT: (&str, &str, &str) = ("packages/app", "devDependencies", "parent");

    #[test]
    fn the_lockfile_decides_which_removal_leaves_a_patch_without_a_package() {
        // A catalog alias, and a package that only the alias installs.
        assert_eq!(kept("is-odd@3.0.1", Some(LOCK), &[ODD, OTHER]), ["odd"]);
        assert_eq!(kept("is-number", Some(LOCK), &[ODD, OTHER]), ["odd"]);
        // The other workspace package still installs the patched package.
        assert!(kept("@scope/deep@2.0.0", Some(LOCK), &[PARENT]).is_empty());
        assert_eq!(
            kept("@scope/deep@2.0.0", Some(LOCK), &[PARENT, APP_PARENT]),
            ["parent", "parent"]
        );
    }

    /// A lockfile with two versions of `is-odd`. The patch is only in 3.0.1.
    const TWO_VERSIONS: &str = "lockfileVersion: '9.0'
patchedDependencies:
  'is-odd@^3.0.0': abc
importers:
  .:
    dependencies:
      is-odd:
        specifier: 2.0.0
        version: 2.0.0
      odd:
        specifier: npm:is-odd@3.0.1
        version: is-odd@3.0.1(patch_hash=abc)
packages:
  is-odd@2.0.0:
    resolution: {integrity: sha512-a}
  is-odd@3.0.1:
    resolution: {integrity: sha512-b}
snapshots:
  is-odd@2.0.0: {}
  is-odd@3.0.1(patch_hash=abc): {}
";

    #[test]
    fn the_hash_in_the_lockfile_decides_which_version_has_the_patch() {
        let is_odd = ("", "dependencies", "is-odd");
        let range = "is-odd@^3.0.0";
        assert_eq!(kept(range, Some(TWO_VERSIONS), &[ODD]), ["odd"]);
        assert!(kept(range, Some(TWO_VERSIONS), &[is_odd]).is_empty());
        // pnpm 9 writes the hash in a mapping.
        let mapping = TWO_VERSIONS.replace(": abc\n", ":\n    hash: abc\n    path: p.patch\n");
        assert_eq!(kept(range, Some(&mapping), &[ODD]), ["odd"]);
        assert!(kept(range, Some(&mapping), &[is_odd]).is_empty());
        // Without a hash, a range can apply to each version.
        let unknown = TWO_VERSIONS.replace("  'is-odd@^3.0.0': abc\n", "");
        assert_eq!(kept(range, Some(&unknown), &[ODD]), ["odd"]);
        assert_eq!(kept(range, Some(&unknown), &[is_odd]), ["is-odd"]);
        for key in ["is-odd@3.0.1-alpha.1 || 3.0.1", "is-odd@3.0.1||4.0.0"] {
            assert_eq!(kept(key, Some(&unknown), &[ODD]), ["odd"], "{key}");
        }
    }

    #[test]
    fn a_nested_project_uses_only_its_own_settings_and_lockfile() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir(root.join(".git")).unwrap();
        let write = |path: &str, text: &str| {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write(
            "pnpm-workspace.yaml",
            "packages: [packages/*]\npatchedDependencies:\n  a: p.patch\n",
        );
        write("pnpm-lock.yaml", LOCK);
        for (path, lockfile) in [
            ("tool", "yarn.lock"),
            ("site", "pnpm-lock.yaml"),
            ("packages/app", "pnpm-lock.yaml"),
        ] {
            write(&format!("{path}/package.json"), "{}");
            write(&format!("{path}/{lockfile}"), "");
        }
        write("own/pnpm-workspace.yaml", "packages: []\n");
        write("packages/lib/package.json", "{}");
        let read = |path: &str| {
            let project = Project::read(root, &root.join(path));
            let lock_dir = project.lock_dir.map(|dir| {
                let relative = dir.strip_prefix(root).unwrap().to_str().unwrap();
                relative.replace('\\', "/")
            });
            (project.patches.len(), lock_dir)
        };
        let lock = |dir: &str| Some(dir.to_owned());
        assert_eq!(read("tool"), (0, None));
        assert_eq!(read("site"), (0, lock("site")));
        assert_eq!(read("own"), (0, None));
        assert_eq!(read("packages/app"), (1, lock("packages/app")));
        assert_eq!(read("packages/lib"), (1, lock("")));
    }

    #[test]
    fn a_patch_that_the_lockfile_does_not_have_falls_back_to_the_names() {
        assert_eq!(kept("other@9.0.0", Some(LOCK), &[OTHER]), ["other"]);
        assert_eq!(kept("other@1.0.0", None, &[OTHER, PARENT]), ["other"]);
        assert_eq!(
            kept("other@1.0.0", Some("importers: ["), &[OTHER]),
            ["other"]
        );
    }

    #[test]
    fn the_name_and_an_exact_version_match_without_a_lockfile() {
        let patch = |version: Option<&str>| PatchedDependency {
            key: "is-odd".to_owned(),
            package_name: "is-odd".to_owned(),
            version: version.map(str::to_owned),
            file: PathBuf::from("package.json"),
        };
        let exact = patch(Some("3.0.1"));
        assert!(names_dependency(&exact, "is-odd", Some("^3.0.0")));
        assert!(names_dependency(&exact, "odd", Some("npm:is-odd@3.0.1")));
        assert!(!names_dependency(&exact, "is-odd", Some("2.0.0")));
        assert!(!names_dependency(&exact, "is-odd", Some("npm:other@3.0.1")));
        assert!(names_dependency(&patch(None), "is-odd", Some("2.0.0")));
        assert!(names_dependency(
            &patch(Some("^3.0.0")),
            "is-odd",
            Some("3.0.1")
        ));
    }
}
