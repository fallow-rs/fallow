//! The test-side importers of the unused dependencies of a production run.

use std::path::{Path, PathBuf};

use fallow_config::PackageJson;
use fallow_graph::graph::ModuleGraph;
use fallow_types::discover::FileId;
use rustc_hash::{FxHashMap, FxHashSet};

/// The files of `test_side_ids` that import each `(manifest, package)` of
/// `targets` through that manifest, in the order of `targets`.
///
/// The nearest `package.json` above an importer that installs the package
/// supplies it. When no manifest between the importer and `root` installs the
/// package, the import relies on a hoisted copy, and each manifest that
/// declares the package can supply it. A manifest with its own copy below its
/// `node_modules` does not supply the hoisted copy when another target can.
pub fn dependency_importers(
    graph: &ModuleGraph,
    test_side_ids: &FxHashSet<FileId>,
    root: &Path,
    targets: &[(PathBuf, String)],
) -> Vec<Vec<PathBuf>> {
    let mut manifests = InstalledPackages::new(root);
    let mut hoisted: FxHashSet<&str> = FxHashSet::default();
    let private: Vec<bool> = targets
        .iter()
        .map(|(manifest, package)| {
            let private = has_private_copy(root, manifest, package);
            if !private {
                hoisted.insert(package);
            }
            private
        })
        .collect();
    targets
        .iter()
        .zip(private)
        .map(|((manifest, package), private)| {
            let supplies_hoisted = !private || !hoisted.contains(package.as_str());
            graph
                .package_usage
                .get(package)
                .into_iter()
                .flatten()
                .filter(|file_id| test_side_ids.contains(file_id))
                .filter_map(|&file_id| graph.module(file_id))
                .filter(|module| {
                    manifests
                        .supplier(&module.path, package)
                        .map_or(supplies_hoisted, |supplier| supplier == *manifest)
                })
                .map(|module| module.path.clone())
                .collect()
        })
        .collect()
}

/// Whether the workspace of `manifest` has its own installed copy of `package`.
/// A copy below the root `node_modules` is the hoisted one.
fn has_private_copy(root: &Path, manifest: &Path, package: &str) -> bool {
    manifest
        .parent()
        .is_some_and(|dir| dir != root && dir.join("node_modules").join(package).is_dir())
}

/// The packages that each `package.json` installs, read one time.
struct InstalledPackages<'a> {
    root: &'a Path,
    by_dir: FxHashMap<PathBuf, FxHashSet<String>>,
}

impl<'a> InstalledPackages<'a> {
    fn new(root: &'a Path) -> Self {
        Self {
            root,
            by_dir: FxHashMap::default(),
        }
    }

    /// The nearest manifest above `file` that installs `package`.
    fn supplier(&mut self, file: &Path, package: &str) -> Option<PathBuf> {
        let root = self.root;
        file.ancestors()
            .skip(1)
            .take_while(|dir| dir.starts_with(root))
            .find(|dir| self.installed_by(dir).contains(package))
            .map(|dir| dir.join("package.json"))
    }

    fn installed_by(&mut self, dir: &Path) -> &FxHashSet<String> {
        let root = self.root;
        self.by_dir.entry(dir.to_path_buf()).or_insert_with(|| {
            let manifest = dir.join("package.json");
            if !manifest.is_file() {
                return FxHashSet::default();
            }
            PackageJson::load_inside(root, &manifest).map_or_default(|pkg| {
                pkg.production_dependency_names()
                    .into_iter()
                    .chain(pkg.dev_dependency_names())
                    .chain(pkg.optional_dependency_names())
                    .collect()
            })
        })
    }
}
