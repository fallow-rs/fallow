//! The per-discovery memo of member manifest loads.

use std::path::{Path, PathBuf};

use rustc_hash::{FxHashMap, FxHashSet};

use super::deno_json::{DENO_JSON_NAMES, load_member_package_manifest_in};

/// The parts of a member manifest that workspace discovery uses. The parsed
/// [`PackageJson`](super::PackageJson) is large, so the memo does not keep it.
#[derive(Debug)]
pub(super) struct MemberManifest {
    pub(super) name: String,
    pub(super) dep_names: Vec<String>,
    /// The targets of the `link:` and `file:` dependencies, as written.
    pub(super) link_targets: Vec<String>,
}

/// The outcome of one member manifest load: the manifest, `None` for a
/// directory with no manifest, or the error.
type ManifestOutcome = Result<Option<MemberManifest>, String>;

fn load_member_manifest(scope: Option<&Path>, dir: &Path) -> ManifestOutcome {
    let loaded = load_member_package_manifest_in(scope, dir)?;
    Ok(loaded.map(|(name, pkg, dep_names)| MemberManifest {
        name,
        dep_names,
        link_targets: pkg
            .local_link_dependencies()
            .into_iter()
            .map(|(_name, target)| target)
            .collect(),
    }))
}

/// Memoized member manifest outcomes for one discovery run.
///
/// The same directory is commonly matched by more than one workspace source
/// (identical globs in `package.json` and `pnpm-workspace.yaml`, tsconfig
/// references overlapping npm workspaces). Each manifest load costs a
/// `package.json` read plus Deno `deno.json` / `deno.jsonc` probes, so repeat
/// visits replay the memoized outcome instead of touching the filesystem again.
///
/// The cache also holds the project scope base of the analysis root (see
/// [`crate::project_scope_base`]), so a member directory that links to
/// another directory inside the project loads.
#[derive(Debug, Default)]
pub(super) struct ManifestCache {
    scope: Option<PathBuf>,
    /// The position in `outcomes` of each loaded directory. A position is a
    /// copy, so a lookup of a loaded directory needs one hash and no owned key.
    positions: FxHashMap<PathBuf, u32>,
    outcomes: Vec<ManifestOutcome>,
}

impl ManifestCache {
    /// An empty cache for a discovery from the analysis root `root`.
    pub(super) fn new(root: &Path) -> Self {
        Self {
            scope: Some(crate::project_scope_base(root)),
            ..Self::default()
        }
    }

    /// The number of memoized outcomes.
    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.outcomes.len()
    }

    /// Load the manifests of `dirs` that the memo does not hold yet, in
    /// parallel. A large monorepo matches hundreds of member directories, and
    /// each load reads and parses files. The caller then registers the
    /// members in order from the memo, so the result order does not change.
    ///
    /// A member whose manifest is a link is left to the load one at a time:
    /// a dangling link logs a warning, and those warnings keep the member
    /// order.
    pub(super) fn prefetch<'d>(&mut self, dirs: impl IntoIterator<Item = &'d Path>) {
        use rayon::prelude::*;
        let mut seen: FxHashSet<&Path> = FxHashSet::default();
        let missing: Vec<&Path> = dirs
            .into_iter()
            .filter(|dir| !self.positions.contains_key(*dir) && seen.insert(*dir))
            .collect();
        let scope = self.scope.as_deref();
        let loaded: Vec<(PathBuf, ManifestOutcome)> = missing
            .par_iter()
            .filter(|dir| !has_linked_manifest(dir))
            .map(|dir| (dir.to_path_buf(), load_member_manifest(scope, dir)))
            .collect();
        for (dir, outcome) in loaded {
            self.insert(dir, outcome);
        }
    }

    /// Store the outcome of a directory that the memo does not hold yet, and
    /// return its position.
    fn insert(&mut self, dir: PathBuf, outcome: ManifestOutcome) -> usize {
        let position = self.outcomes.len();
        self.outcomes.push(outcome);
        self.positions.insert(dir, position as u32);
        position
    }
}

/// True when a manifest name of `dir` (`package.json`, `deno.json` or
/// `deno.jsonc`) is a link.
fn has_linked_manifest(dir: &Path) -> bool {
    std::iter::once("package.json")
        .chain(DENO_JSON_NAMES.iter().copied())
        .any(|name| {
            dir.join(name)
                .symlink_metadata()
                .is_ok_and(|meta| meta.file_type().is_symlink())
        })
}

/// Load a member manifest through the per-discovery memo. A repeat visit gets
/// the outcome of the first load, also when it is an error.
pub(super) fn load_member_package_manifest_cached<'c>(
    dir: &Path,
    cache: &'c mut ManifestCache,
) -> &'c ManifestOutcome {
    let position = match cache.positions.get(dir) {
        Some(&position) => position as usize,
        None => {
            let outcome = load_member_manifest(cache.scope.as_deref(), dir);
            cache.insert(dir.to_path_buf(), outcome)
        }
    };
    &cache.outcomes[position]
}

#[cfg(test)]
mod tests {
    use super::{ManifestCache, load_member_package_manifest_cached};

    /// The per-discovery [`ManifestCache`] memoizes `Err` outcomes and every
    /// repeat visit must get the same `Err` back. Both callers that can reach
    /// one member (`register_matched_workspace` for an npm glob and
    /// `load_tsconfig_workspace_package` for a tsconfig reference) diagnose
    /// from the outcome the cache hands them, so a replay that degraded to
    /// `Ok(None)` would silently drop the diagnostic on whichever source is
    /// second. No end-to-end assertion can witness that: `Ok(None)` and `Err`
    /// both fall back to the directory name for the workspace, and the
    /// discovery fold collapses the two byte-identical diagnostics into one
    /// either way.
    #[test]
    fn manifest_cache_replays_the_same_err_on_every_visit() {
        let dir = tempfile::tempdir().expect("create temp dir");
        let member = dir.path().join("packages").join("bad");
        std::fs::create_dir_all(&member).unwrap();
        std::fs::write(member.join("package.json"), r"{,}").unwrap();

        let mut cache = ManifestCache::default();
        let first = load_member_package_manifest_cached(&member, &mut cache)
            .as_ref()
            .expect_err("a malformed member manifest is an Err")
            .clone();
        assert_eq!(cache.len(), 1, "the outcome is memoized: {cache:?}");

        std::fs::remove_file(member.join("package.json")).unwrap();
        let replayed = load_member_package_manifest_cached(&member, &mut cache)
            .as_ref()
            .expect_err("the memoized Err replays instead of re-reading the directory");
        assert_eq!(
            *replayed, first,
            "the replayed outcome is byte-identical to the first, so both \
             workspace sources diagnose the same member the same way"
        );
    }

    /// A prefetch stores the same outcome that a load one at a time gives,
    /// for a valid, a malformed and a missing manifest.
    #[test]
    fn manifest_cache_prefetch_stores_the_outcome_of_a_single_load() {
        let dir = tempfile::tempdir().expect("create temp dir");
        let packages = dir.path().join("packages");
        let (good, bad, empty) = (
            packages.join("good"),
            packages.join("bad"),
            packages.join("empty"),
        );
        for member in [&good, &bad, &empty] {
            std::fs::create_dir_all(member).unwrap();
        }
        std::fs::write(good.join("package.json"), r#"{"name":"good"}"#).unwrap();
        std::fs::write(bad.join("package.json"), r"{,}").unwrap();

        let mut prefetched = ManifestCache::new(dir.path());
        prefetched.prefetch([good.as_path(), bad.as_path(), empty.as_path()]);
        assert_eq!(
            prefetched.len(),
            3,
            "each member is memoized: {prefetched:?}"
        );
        let mut single = ManifestCache::new(dir.path());
        for member in [&good, &bad, &empty] {
            // `MemberManifest` has no `PartialEq`, so the debug forms compare.
            assert_eq!(
                format!(
                    "{:?}",
                    load_member_package_manifest_cached(member, &mut prefetched)
                ),
                format!(
                    "{:?}",
                    load_member_package_manifest_cached(member, &mut single)
                ),
                "{}",
                member.display()
            );
        }
    }

    /// A member with a linked manifest stays out of the prefetch, so the
    /// load one at a time logs its dangling-link warning in member order.
    #[cfg(unix)]
    #[test]
    fn manifest_cache_prefetch_leaves_a_linked_manifest_to_the_ordered_load() {
        let dir = tempfile::tempdir().expect("create temp dir");
        let linked = dir.path().join("packages").join("linked");
        std::fs::create_dir_all(&linked).unwrap();
        std::os::unix::fs::symlink(dir.path().join("gone.json"), linked.join("package.json"))
            .unwrap();

        let mut cache = ManifestCache::new(dir.path());
        cache.prefetch([linked.as_path(), linked.as_path()]);
        assert_eq!(
            cache.len(),
            0,
            "the linked member is not prefetched: {cache:?}"
        );
        assert!(matches!(
            load_member_package_manifest_cached(&linked, &mut cache),
            Ok(None)
        ));
    }
}
