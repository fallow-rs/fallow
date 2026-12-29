//! The package manifests of a project and the lookup of the package that
//! holds a file.

use std::path::{Path, PathBuf};

use fallow_types::AncestorIndex;
use rustc_hash::FxHashMap;

use super::application_root::ApplicationDirs;
use super::declared_package::UnindexedManifests;
use super::types::PackageManifestInfo;

/// The enclosing manifest that declares a dependency on a package, together
/// with its declared version specifiers.
pub(super) struct DeclaredDependency<'a> {
    pub manifest: &'a PackageManifestInfo,
    pub specs: Vec<&'a str>,
}

/// The package manifests of a project, with an index from each package root
/// to its manifests.
///
/// A failed bare import looks up the manifest of the package that holds the
/// importing file. A scan of every manifest for each such import cost most of
/// the resolve stage in a monorepo with hundreds of packages. The index
/// looks up the ancestors of the file instead.
#[derive(Debug, Clone, Default)]
pub(super) struct PackageManifests {
    list: Vec<PackageManifestInfo>,
    /// Positions in `list`, by `root` and by `canonical_root`.
    by_root: AncestorIndex<Vec<usize>>,
    /// Positions in `list`, by declared package `name`.
    by_name: FxHashMap<String, Vec<usize>>,
    /// Positions of the manifests with an empty root, which holds every path.
    empty_roots: Vec<usize>,
    pub(super) application_dirs: ApplicationDirs,
    pub(super) unindexed: UnindexedManifests,
}

impl PackageManifests {
    pub(super) fn new(list: Vec<PackageManifestInfo>) -> Self {
        let mut by_root: FxHashMap<PathBuf, Vec<usize>> = FxHashMap::default();
        let mut by_name: FxHashMap<String, Vec<usize>> = FxHashMap::default();
        let mut empty_roots = Vec::new();
        for (position, manifest) in list.iter().enumerate() {
            if let Some(name) = &manifest.name {
                by_name.entry(name.clone()).or_default().push(position);
            }
            for root in [&manifest.root, &manifest.canonical_root] {
                if root.as_os_str().is_empty() {
                    if empty_roots.last() != Some(&position) {
                        empty_roots.push(position);
                    }
                    continue;
                }
                let positions = by_root.entry(root.clone()).or_default();
                if positions.last() != Some(&position) {
                    positions.push(position);
                }
            }
        }
        Self {
            list,
            by_root: by_root.into_iter().collect(),
            by_name,
            empty_roots,
            application_dirs: ApplicationDirs::default(),
            unindexed: UnindexedManifests::default(),
        }
    }

    /// Whether any project manifest declares `package_name` as its own name.
    pub(super) fn has_name(&self, package_name: &str) -> bool {
        self.by_name.contains_key(package_name)
    }

    /// Iterate over every project manifest whose `name` equals `package_name`.
    pub(super) fn manifests_named<'a>(
        &'a self,
        package_name: &str,
    ) -> impl Iterator<Item = &'a PackageManifestInfo> {
        self.by_name
            .get(package_name)
            .into_iter()
            .flat_map(|positions| positions.iter().map(|&pos| &self.list[pos]))
    }

    /// Report the targets of each `imports` map. The resolver follows such a
    /// target itself, so the import site names only the `#` key.
    pub(super) fn note_import_map_requests(&self) {
        fn note(value: &serde_json::Value) {
            match value {
                serde_json::Value::String(target) => crate::missed_probes::note_request(target),
                serde_json::Value::Array(targets) => targets.iter().for_each(note),
                serde_json::Value::Object(targets) => targets.values().for_each(note),
                _ => {}
            }
        }
        self.list
            .iter()
            .filter_map(|manifest| manifest.package_json.imports.as_ref())
            .for_each(note);
    }

    /// The manifest whose `root` or `canonical_root` holds `from_file`, with
    /// the most components in `root`. On a tie, the manifest that comes last
    /// in the list wins.
    pub(super) fn nearest(&self, from_file: &Path) -> Option<&PackageManifestInfo> {
        let mut positions: Vec<usize> = self.empty_roots.clone();
        for found in self.by_root.containing(from_file) {
            positions.extend_from_slice(found);
        }
        positions.sort_unstable();
        positions.dedup();
        positions
            .into_iter()
            .map(|position| &self.list[position])
            .max_by_key(|manifest| manifest.root.components().count())
    }

    /// Whether any manifest whose `root` or `canonical_root` holds `from_file`
    /// declares `package_name` as a dependency.
    pub(super) fn declares_dependency(&self, from_file: &Path, package_name: &str) -> bool {
        let declares = |pos: &usize| self.list[*pos].package_json.has_dependency(package_name);
        self.empty_roots.iter().any(declares)
            || self
                .by_root
                .containing(from_file)
                .any(|positions| positions.iter().any(declares))
    }

    /// Find the nearest enclosing manifest of `from_file` that declares
    /// `package_name`.
    ///
    /// Concrete dependency sections (`dependencies`, `devDependencies`,
    /// `optionalDependencies`) take precedence over `peerDependencies`,
    /// because an ancestor's concrete installation satisfies a child's peer
    /// constraint in a monorepo.
    pub(super) fn nearest_declaring_dependency(
        &self,
        from_file: &Path,
        package_name: &str,
    ) -> Option<DeclaredDependency<'_>> {
        let mut peer_match: Option<DeclaredDependency<'_>> = None;
        for positions in self.by_root.containing(from_file) {
            for &pos in positions.iter().rev() {
                if let Some(found) =
                    self.match_declared_dependency(pos, package_name, &mut peer_match)
                {
                    return Some(found);
                }
            }
        }
        for &pos in self.empty_roots.iter().rev() {
            if let Some(found) = self.match_declared_dependency(pos, package_name, &mut peer_match)
            {
                return Some(found);
            }
        }
        peer_match
    }

    fn match_declared_dependency<'a>(
        &'a self,
        pos: usize,
        package_name: &str,
        peer_match: &mut Option<DeclaredDependency<'a>>,
    ) -> Option<DeclaredDependency<'a>> {
        let manifest = &self.list[pos];
        let mut concrete = manifest
            .package_json
            .concrete_dependency_specs(package_name);
        if let Some(first) = concrete.next() {
            let mut specs = vec![first];
            specs.extend(concrete);
            return Some(DeclaredDependency { manifest, specs });
        }
        if peer_match.is_none()
            && let Some(spec) = manifest.package_json.peer_dependency_spec(package_name)
        {
            *peer_match = Some(DeclaredDependency {
                manifest,
                specs: vec![spec],
            });
        }
        None
    }
}

impl std::ops::Deref for PackageManifests {
    type Target = [PackageManifestInfo];

    fn deref(&self) -> &Self::Target {
        &self.list
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::{PackageManifestInfo, PackageManifests};

    #[test]
    fn nearest_package_manifest_returns_deepest_match() {
        let root1 = PathBuf::from("/project");
        let root2 = PathBuf::from("/project/packages/ui");
        let m1 = PackageManifestInfo {
            root: root1.clone(),
            canonical_root: root1,
            name: Some("root".to_string()),
            package_json: fallow_config::PackageJson::default(),
            deno_import_map: Vec::new(),
        };
        let m2 = PackageManifestInfo {
            root: root2.clone(),
            canonical_root: root2,
            name: Some("@myorg/ui".to_string()),
            package_json: fallow_config::PackageJson::default(),
            deno_import_map: Vec::new(),
        };
        let manifests = PackageManifests::new(vec![m1, m2]);
        let from_file = Path::new("/project/packages/ui/src/index.ts");
        let result = manifests.nearest(from_file);
        assert_eq!(
            result.and_then(|m| m.name.as_deref()),
            Some("@myorg/ui"),
            "should pick the deepest (longest path) manifest that contains the file"
        );
    }

    /// The index gives the manifest that a scan of every manifest gives: the
    /// deepest `root` that holds the file through `root` or
    /// `canonical_root`, and on a tie the last one in the list.
    #[test]
    fn nearest_package_manifest_matches_a_scan_of_every_manifest() {
        let manifest = |name: &str, root: &str, canonical_root: &str| PackageManifestInfo {
            root: PathBuf::from(root),
            canonical_root: PathBuf::from(canonical_root),
            name: Some(name.to_string()),
            package_json: fallow_config::PackageJson::default(),
            deno_import_map: Vec::new(),
        };
        let list = vec![
            manifest("root", "/repo", "/repo"),
            manifest("app", "/repo/apps/app", "/repo/apps/app"),
            manifest("linked", "/repo/linked", "/store/real/pkg"),
            manifest("twin-a", "/repo/libs/twin", "/repo/libs/twin"),
            manifest("twin-b", "/repo/libs/twin", "/repo/libs/twin"),
            manifest("empty", "", ""),
            manifest("dotted", "/repo/./dots/", "/repo/dots"),
        ];
        let scan = |from_file: &Path| {
            list.iter()
                .filter(|manifest| {
                    from_file.starts_with(&manifest.root)
                        || from_file.starts_with(&manifest.canonical_root)
                })
                .max_by_key(|manifest| manifest.root.components().count())
                .and_then(|manifest| manifest.name.clone())
        };
        let manifests = PackageManifests::new(list.clone());
        for file in [
            "/repo/apps/app/src/a.ts",
            "/repo/apps/other/a.ts",
            "/store/real/pkg/index.js",
            "/repo/libs/twin/a.ts",
            "/repo/dots/a.ts",
            "/elsewhere/a.ts",
            "relative/a.ts",
            "/repo/apps/app/../app/a.ts",
        ] {
            let from_file = Path::new(file);
            assert_eq!(
                manifests.nearest(from_file).and_then(|m| m.name.clone()),
                scan(from_file),
                "{file}"
            );
        }
    }

    #[test]
    fn nearest_package_manifest_no_match_returns_none() {
        let root = PathBuf::from("/project/packages/ui");
        let m = PackageManifestInfo {
            root: root.clone(),
            canonical_root: root,
            name: Some("@myorg/ui".to_string()),
            package_json: fallow_config::PackageJson::default(),
            deno_import_map: Vec::new(),
        };
        let manifests = PackageManifests::new(vec![m]);
        // File is outside the manifest root.
        let from_file = Path::new("/other/project/src/index.ts");
        let result = manifests.nearest(from_file);
        assert!(
            result.is_none(),
            "file outside all manifest roots should return None"
        );
    }

    #[test]
    fn declares_dependency_checks_enclosing_manifests_without_sibling_leak() {
        let make = |name: &str, root: &str, dep: &str| PackageManifestInfo {
            root: PathBuf::from(root),
            canonical_root: PathBuf::from(root),
            name: Some(name.to_string()),
            package_json: fallow_config::PackageJson::parse(&format!(
                r#"{{"dependencies":{{"{dep}":"1.0.0"}}}}"#
            ))
            .expect("valid package.json"),
            deno_import_map: Vec::new(),
        };
        let manifests = PackageManifests::new(vec![
            make("root", "/repo", "root-dep"),
            make("web", "/repo/packages/web", "web-dep"),
            make("sibling", "/repo/packages/sibling", "sibling-dep"),
        ]);
        let web_file = Path::new("/repo/packages/web/src/styles.css");
        assert!(manifests.declares_dependency(web_file, "web-dep"));
        assert!(manifests.declares_dependency(web_file, "root-dep"));
        assert!(!manifests.declares_dependency(web_file, "sibling-dep"));
    }

    #[test]
    fn nearest_declaring_dependency_prefers_nearest_concrete_then_ancestor_then_peer() {
        let make = |name: &str, root: &str, json: &str| PackageManifestInfo {
            root: PathBuf::from(root),
            canonical_root: PathBuf::from(root),
            name: Some(name.to_string()),
            package_json: fallow_config::PackageJson::parse(json).expect("valid package.json"),
            deno_import_map: Vec::new(),
        };
        let manifests = PackageManifests::new(vec![
            make(
                "root",
                "/repo",
                r#"{"devDependencies":{"storybook":"^9.0.0","shared":"^1.0.0"}}"#,
            ),
            make(
                "lib",
                "/repo/packages/lib",
                r#"{"dependencies":{"shared":"workspace:*"},"peerDependencies":{"storybook":"*","peer-only":">=2.0.0"}}"#,
            ),
        ]);
        let lib_file = Path::new("/repo/packages/lib/src/index.ts");

        let shared = manifests
            .nearest_declaring_dependency(lib_file, "shared")
            .expect("shared declared");
        assert_eq!(shared.manifest.name.as_deref(), Some("lib"));
        assert_eq!(shared.specs, vec!["workspace:*"]);

        let storybook = manifests
            .nearest_declaring_dependency(lib_file, "storybook")
            .expect("storybook declared");
        assert_eq!(storybook.manifest.name.as_deref(), Some("root"));
        assert_eq!(storybook.specs, vec!["^9.0.0"]);

        let peer_only = manifests
            .nearest_declaring_dependency(lib_file, "peer-only")
            .expect("peer-only declared");
        assert_eq!(peer_only.manifest.name.as_deref(), Some("lib"));
        assert_eq!(peer_only.specs, vec![">=2.0.0"]);

        assert!(
            manifests
                .nearest_declaring_dependency(lib_file, "missing")
                .is_none()
        );
    }
}
