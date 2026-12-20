//! Memoized symlink detection for duplication file filtering and report
//! annotation.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, PoisonError, RwLock};

use fallow_types::discover::DiscoveredSymlinks;
use rustc_hash::{FxHashMap, FxHashSet};

use super::types::DuplicationReport;

enum CacheStep {
    Done,
    Symlink,
    Probe {
        is_ancestor: bool,
        cell: Option<Arc<OnceLock<bool>>>,
    },
}

enum SymlinkLookup<'a> {
    /// Discovery proved no symlinks exist below `root`.
    None,
    /// Discovery recorded the exact set of symlinked source files below `root`.
    Known(FxHashSet<&'a Path>),
    /// Symlink state was not recorded; probe lazily with `symlink_metadata`.
    Probe(RwLock<FxHashMap<PathBuf, Arc<OnceLock<bool>>>>),
}

/// Memoizes symlink checks for paths below a project root.
///
/// When discovery recorded exact symlink facts, lookups check immutable sets
/// (or return `false` in O(1) when no symlinks exist below `root`) without
/// `lstat` syscalls or lock contention. When symlink state is unknown, ancestor
/// directory components below `root` are cached using a per-directory
/// `OnceLock`, so parallel file filtering probes each shared parent directory
/// at most once without holding the map lock during `lstat` and avoids taking a
/// write lock for leaf file paths.
pub(super) struct SymlinkMemo<'a> {
    root: &'a Path,
    lookup: SymlinkLookup<'a>,
}

impl<'a> SymlinkMemo<'a> {
    pub(super) fn new(root: &'a Path) -> Self {
        Self {
            root,
            lookup: SymlinkLookup::Probe(RwLock::new(FxHashMap::default())),
        }
    }

    pub(super) fn from_discovered(root: &'a Path, discovered: &'a DiscoveredSymlinks) -> Self {
        let lookup = match discovered {
            DiscoveredSymlinks::Unknown => SymlinkLookup::Probe(RwLock::new(FxHashMap::default())),
            DiscoveredSymlinks::Known(targets) if targets.is_empty() => SymlinkLookup::None,
            DiscoveredSymlinks::Known(targets) => {
                SymlinkLookup::Known(targets.iter().map(|(link, _)| link.as_path()).collect())
            }
        };
        Self { root, lookup }
    }

    /// Whether `path` is a symlink, or lies under a symlinked directory, below
    /// `self.root`. Components of `self.root` itself are not checked, so a
    /// project opened through a symlinked path (such as `/tmp` on macOS) is
    /// not affected.
    pub(super) fn is_symlinked(&self, path: &Path) -> bool {
        self.is_symlinked_with(path, |candidate| {
            std::fs::symlink_metadata(candidate)
                .is_ok_and(|metadata| metadata.file_type().is_symlink())
        })
    }

    fn is_known_symlink(&self, path: &Path, files: &FxHashSet<&Path>) -> bool {
        path != self.root && path.strip_prefix(self.root).is_ok() && files.contains(path)
    }

    fn advance_cached(
        components_cache: &RwLock<FxHashMap<PathBuf, Arc<OnceLock<bool>>>>,
        current: &mut PathBuf,
        components: &mut std::iter::Peekable<std::path::Components<'_>>,
    ) -> CacheStep {
        let cache = components_cache
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        while let Some(component) = components.next() {
            current.push(component);
            let is_ancestor = components.peek().is_some();
            match cache.get(current).map(|cell| (cell, cell.get())) {
                Some((_, Some(&true))) => return CacheStep::Symlink,
                Some((_, Some(&false))) => {}
                Some((cell, None)) => {
                    return CacheStep::Probe {
                        is_ancestor,
                        cell: Some(Arc::clone(cell)),
                    };
                }
                None => {
                    return CacheStep::Probe {
                        is_ancestor,
                        cell: None,
                    };
                }
            }
        }
        CacheStep::Done
    }

    fn is_symlinked_with(&self, path: &Path, mut probe: impl FnMut(&Path) -> bool) -> bool {
        let components_cache = match &self.lookup {
            SymlinkLookup::None => return false,
            SymlinkLookup::Known(files) => return self.is_known_symlink(path, files),
            SymlinkLookup::Probe(cache) => cache,
        };
        let Ok(relative) = path.strip_prefix(self.root) else {
            return false;
        };
        let mut current = self.root.to_path_buf();
        let mut components = relative.components().peekable();

        loop {
            let (is_ancestor, existing_cell) =
                match Self::advance_cached(components_cache, &mut current, &mut components) {
                    CacheStep::Done => return false,
                    CacheStep::Symlink => return true,
                    CacheStep::Probe { is_ancestor, cell } => (is_ancestor, cell),
                };

            if !is_ancestor {
                return match existing_cell {
                    Some(cell) => *cell.get_or_init(|| probe(&current)),
                    None => probe(&current),
                };
            }

            let cell = existing_cell.unwrap_or_else(|| {
                let mut cache = components_cache
                    .write()
                    .unwrap_or_else(PoisonError::into_inner);
                Arc::clone(
                    cache
                        .entry(current.clone())
                        .or_insert_with(|| Arc::new(OnceLock::new())),
                )
            });
            if *cell.get_or_init(|| probe(&current)) {
                return true;
            }
        }
    }
}

/// Set `is_symlink` on each clone instance using the shared symlink memo.
///
/// The instances of a report share most of their files and directories, so
/// each file and parent directory below the root is probed at most once.
pub(super) fn mark_symlinked_instances(report: &mut DuplicationReport, symlinks: &SymlinkMemo<'_>) {
    if matches!(symlinks.lookup, SymlinkLookup::None) {
        return;
    }
    let mut symlinked_files: FxHashMap<PathBuf, bool> = FxHashMap::default();
    for instance in report
        .clone_groups
        .iter_mut()
        .flat_map(|group| group.instances.iter_mut())
    {
        instance.is_symlink = *symlinked_files
            .entry(instance.file.clone())
            .or_insert_with(|| symlinks.is_symlinked(&instance.file));
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::cell::RefCell;

    use rayon::prelude::*;

    use super::*;
    use crate::discover::{DiscoveredFile, FileId};
    use crate::duplication::detector::{DuplicationConfig, detect_duplication};

    const CODE: &str = r#"
export function repeatedHelper(input: string): string {
    const trimmed = input.trim();
    const lowered = trimmed.toLowerCase();
    const compact = lowered.replaceAll(" ", "-");
    return compact;
}
"#;
    const OTHER: &str = r"
export function otherHelper(value: number): number {
    const doubled = value * 2;
    const shifted = doubled + 7;
    const clamped = Math.min(shifted, 100);
    return clamped;
}
";

    /// Uncached reference check used as the test oracle for `SymlinkMemo`.
    fn is_symlinked_path_direct(root: &Path, path: &Path) -> bool {
        let Ok(relative) = path.strip_prefix(root) else {
            return false;
        };
        let mut current = root.to_path_buf();
        relative.components().any(|component| {
            current.push(component);
            std::fs::symlink_metadata(&current)
                .is_ok_and(|metadata| metadata.file_type().is_symlink())
        })
    }

    /// `src/real.ts` with a file symlink `src/link.ts` to it, a directory
    /// symlink `src/linked-dir` to `shared/`, and two real copies of `OTHER`
    /// (`shared/other.ts` and `src/other-copy.ts`).
    fn fixture() -> (tempfile::TempDir, Vec<DiscoveredFile>) {
        let dir = tempfile::tempdir().expect("create temp dir");
        let src = dir.path().join("src");
        let shared = dir.path().join("shared");
        std::fs::create_dir_all(&src).expect("create src");
        std::fs::create_dir_all(&shared).expect("create shared");
        std::fs::write(src.join("real.ts"), CODE).expect("write real");
        std::os::unix::fs::symlink("real.ts", src.join("link.ts")).expect("file symlink");
        std::fs::write(shared.join("other.ts"), OTHER).expect("write other");
        std::fs::write(src.join("other-copy.ts"), OTHER).expect("write copy");
        std::os::unix::fs::symlink("../shared", src.join("linked-dir")).expect("directory symlink");
        let paths = [
            src.join("real.ts"),
            src.join("link.ts"),
            shared.join("other.ts"),
            src.join("other-copy.ts"),
            src.join("linked-dir").join("other.ts"),
        ];
        let files = paths
            .into_iter()
            .enumerate()
            .map(|(index, path)| DiscoveredFile {
                id: FileId(u32::try_from(index).expect("small index")),
                path,
                size_bytes: 0,
            })
            .collect();
        (dir, files)
    }

    fn config(ignore_symlinks: bool) -> DuplicationConfig {
        DuplicationConfig {
            min_tokens: 5,
            min_lines: 2,
            ignore_symlinks,
            ..DuplicationConfig::default()
        }
    }

    fn instances(report: &DuplicationReport, root: &Path) -> Vec<Vec<(String, bool)>> {
        report
            .clone_groups
            .iter()
            .map(|group| {
                let mut instances: Vec<(String, bool)> = group
                    .instances
                    .iter()
                    .map(|instance| {
                        let relative = instance.file.strip_prefix(root).expect("under root");
                        (
                            relative.to_string_lossy().replace('\\', "/"),
                            instance.is_symlink,
                        )
                    })
                    .collect();
                instances.sort();
                instances
            })
            .collect()
    }

    #[test]
    fn symlinked_instances_are_reported_and_marked_when_included() {
        let (dir, files) = fixture();
        let report = detect_duplication(dir.path(), &files, &config(false), None, None).report;
        let mut groups = instances(&report, dir.path());
        groups.sort();
        assert_eq!(
            groups,
            vec![
                vec![
                    ("shared/other.ts".to_owned(), false),
                    ("src/linked-dir/other.ts".to_owned(), true),
                    ("src/other-copy.ts".to_owned(), false),
                ],
                vec![
                    ("src/link.ts".to_owned(), true),
                    ("src/real.ts".to_owned(), false),
                ],
            ]
        );
        let json = serde_json::to_value(&report.clone_groups[0].instances).expect("json");
        for instance in json.as_array().expect("array") {
            assert_ne!(
                instance.get("is_symlink"),
                Some(&serde_json::Value::Bool(false)),
                "is_symlink is omitted when false"
            );
        }
        let mut family_marks: Vec<(String, bool)> = report
            .clone_families
            .iter()
            .flat_map(|family| family.groups.iter())
            .flat_map(|group| group.instances.iter())
            .filter(|instance| instance.is_symlink)
            .map(|instance| {
                let relative = instance.file.strip_prefix(dir.path()).expect("under root");
                (relative.to_string_lossy().replace('\\', "/"), true)
            })
            .collect();
        family_marks.sort();
        assert_eq!(
            family_marks,
            vec![
                ("src/link.ts".to_owned(), true),
                ("src/linked-dir/other.ts".to_owned(), true),
            ],
            "clone families carry the same symlink marks as clone groups"
        );
    }

    #[test]
    fn cached_symlink_check_matches_the_direct_check() {
        let (dir, files) = fixture();
        let memo = SymlinkMemo::new(dir.path());
        let mut paths: Vec<PathBuf> = files.into_iter().map(|file| file.path).collect();
        paths.push(dir.path().join("src"));
        paths.push(dir.path().to_path_buf());
        paths.push(PathBuf::from("/outside/the/root.ts"));
        for _ in 0..2 {
            for path in &paths {
                assert_eq!(
                    memo.is_symlinked(path),
                    is_symlinked_path_direct(dir.path(), path),
                    "{}",
                    path.display()
                );
            }
        }
    }

    #[test]
    fn symlink_memo_caches_shared_parent_directories_and_short_circuits_linked_dirs() {
        let dir = tempfile::tempdir().expect("create temp dir");
        let root = dir.path();
        let nested = root.join("src/features/auth");
        let shared = root.join("shared");
        std::fs::create_dir_all(&nested).expect("create nested");
        std::fs::create_dir_all(&shared).expect("create shared");
        for i in 0..4 {
            std::fs::write(nested.join(format!("file-{i}.ts")), CODE).expect("write nested file");
            std::fs::write(shared.join(format!("shared-{i}.ts")), OTHER)
                .expect("write shared file");
        }
        let linked_dir = root.join("src/linked");
        std::os::unix::fs::symlink("../shared", &linked_dir).expect("symlink dir");

        let memo = SymlinkMemo::new(root);
        let probes: RefCell<FxHashMap<PathBuf, usize>> = RefCell::new(FxHashMap::default());
        let check = |path: &Path| {
            memo.is_symlinked_with(path, |candidate| {
                *probes
                    .borrow_mut()
                    .entry(candidate.to_path_buf())
                    .or_default() += 1;
                std::fs::symlink_metadata(candidate)
                    .is_ok_and(|metadata| metadata.file_type().is_symlink())
            })
        };

        for i in 0..4 {
            assert!(!check(&nested.join(format!("file-{i}.ts"))));
            assert!(check(&linked_dir.join(format!("shared-{i}.ts"))));
        }

        let probes = probes.into_inner();
        assert_eq!(probes.get(&root.join("src")), Some(&1));
        assert_eq!(probes.get(&root.join("src/features")), Some(&1));
        assert_eq!(probes.get(&nested), Some(&1));
        assert_eq!(probes.get(&linked_dir), Some(&1));
        for i in 0..4 {
            assert_eq!(probes.get(&nested.join(format!("file-{i}.ts"))), Some(&1));
            assert_eq!(
                probes.get(&linked_dir.join(format!("shared-{i}.ts"))),
                None,
                "files under a symlinked directory must not be probed"
            );
        }
    }

    #[test]
    fn symlink_memo_matches_direct_check_under_parallel_filtering() {
        let dir = tempfile::tempdir().expect("create temp dir");
        let root = dir.path();
        let real_dir = root.join("packages/app/src");
        let shared_dir = root.join("packages/shared");
        std::fs::create_dir_all(&real_dir).expect("create real dir");
        std::fs::create_dir_all(&shared_dir).expect("create shared dir");
        std::os::unix::fs::symlink("../../shared", real_dir.join("linked")).expect("dir symlink");

        let mut paths = Vec::new();
        for i in 0..32 {
            let real_file = real_dir.join(format!("mod_{i}.ts"));
            std::fs::write(&real_file, CODE).expect("write real");
            paths.push(real_file);

            let file_link = real_dir.join(format!("link_{i}.ts"));
            std::os::unix::fs::symlink(format!("mod_{i}.ts"), &file_link).expect("file symlink");
            paths.push(file_link);

            let shared_file = shared_dir.join(format!("shared_{i}.ts"));
            std::fs::write(&shared_file, OTHER).expect("write shared");
            paths.push(shared_file);
            paths.push(real_dir.join("linked").join(format!("shared_{i}.ts")));
        }

        let memo = SymlinkMemo::new(root);
        let results: Vec<(PathBuf, bool, bool)> = paths
            .par_iter()
            .map(|path| {
                (
                    path.clone(),
                    memo.is_symlinked(path),
                    is_symlinked_path_direct(root, path),
                )
            })
            .collect();

        for (path, cached, direct) in results {
            assert_eq!(cached, direct, "mismatch for {}", path.display());
        }
    }

    #[test]
    fn symlink_memo_probes_shared_cold_directory_once_under_concurrent_access() {
        use std::sync::Barrier;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let dir = tempfile::tempdir().expect("create temp dir");
        let root = dir.path();
        let nested = root.join("src/shared");
        std::fs::create_dir_all(&nested).expect("create nested");
        let files: Vec<PathBuf> = (0..4)
            .map(|i| {
                let path = nested.join(format!("file-{i}.ts"));
                std::fs::write(&path, CODE).expect("write file");
                path
            })
            .collect();

        let memo = SymlinkMemo::new(root);
        let barrier = Barrier::new(files.len());
        let src_probes = AtomicUsize::new(0);
        let shared_probes = AtomicUsize::new(0);

        let nested = nested.as_path();
        std::thread::scope(|scope| {
            for path in &files {
                let memo = &memo;
                let barrier = &barrier;
                let src_probes = &src_probes;
                let shared_probes = &shared_probes;
                scope.spawn(move || {
                    barrier.wait();
                    let result = memo.is_symlinked_with(path, |candidate| {
                        if candidate == root.join("src") {
                            src_probes.fetch_add(1, Ordering::Relaxed);
                        } else if candidate == nested {
                            shared_probes.fetch_add(1, Ordering::Relaxed);
                        }
                        std::fs::symlink_metadata(candidate)
                            .is_ok_and(|metadata| metadata.file_type().is_symlink())
                    });
                    assert!(!result);
                });
            }
        });

        assert_eq!(
            src_probes.load(Ordering::Relaxed),
            1,
            "concurrent cold miss must probe shared parent dir once"
        );
        assert_eq!(
            shared_probes.load(Ordering::Relaxed),
            1,
            "concurrent cold miss must probe shared nested dir once"
        );
    }

    #[test]
    fn ignore_symlinks_drops_symlinked_instances_and_keeps_real_duplication() {
        let (dir, files) = fixture();
        let report = detect_duplication(dir.path(), &files, &config(true), None, None).report;
        assert_eq!(
            instances(&report, dir.path()),
            vec![vec![
                ("shared/other.ts".to_owned(), false),
                ("src/other-copy.ts".to_owned(), false),
            ]],
            "the file-symlink group has one instance left and disappears"
        );
        assert_eq!(report.stats.total_files, 3);
    }

    #[test]
    fn ignore_symlinks_skips_symlinked_test_files_before_default_ignore_counts() {
        let dir = tempfile::tempdir().expect("create temp dir");
        let src = dir.path().join("src");
        std::fs::create_dir_all(&src).expect("create src");
        let real = src.join("real.ts");
        let linked_test = src.join("real.test.ts");
        std::fs::write(&real, CODE).expect("write real");
        std::os::unix::fs::symlink("real.ts", &linked_test).expect("test file symlink");

        let files = vec![
            DiscoveredFile {
                id: FileId(0),
                path: real,
                size_bytes: CODE.len() as u64,
            },
            DiscoveredFile {
                id: FileId(1),
                path: linked_test,
                size_bytes: CODE.len() as u64,
            },
        ];

        let analysis = detect_duplication(dir.path(), &files, &config(true), None, None);
        assert_eq!(analysis.report.stats.total_files, 1);
        assert_eq!(
            analysis.default_ignore_skips.total, 0,
            "symlink skip runs before default ignore counting"
        );
    }

    #[test]
    fn from_discovered_empty_known_returns_false_without_probing() {
        let dir = tempfile::tempdir().expect("create temp dir");
        let root = dir.path();
        let discovered = DiscoveredSymlinks::empty_known();
        let memo = SymlinkMemo::from_discovered(root, &discovered);

        assert!(matches!(memo.lookup, SymlinkLookup::None));
        for path in [
            root.join("src/index.ts"),
            root.join("src/nested/helper.ts"),
            root.to_path_buf(),
            PathBuf::from("/outside/root.ts"),
        ] {
            let result = memo.is_symlinked_with(&path, |_| {
                panic!("empty Known symlink state must never probe the filesystem");
            });
            assert!(!result, "{}", path.display());
        }
    }

    #[test]
    fn from_discovered_known_matches_direct_file_symlinks_without_probing() {
        let (dir, files) = fixture();
        let root = dir.path();
        let mut discovered = DiscoveredSymlinks::empty_known();
        discovered.record(root.join("src/link.ts"), root.join("src/real.ts"));
        let memo = SymlinkMemo::from_discovered(root, &discovered);

        let paths: Vec<PathBuf> = files
            .into_iter()
            .map(|file| file.path)
            .filter(|path| !path.starts_with(root.join("src/linked-dir")))
            .chain([
                root.join("src"),
                root.to_path_buf(),
                PathBuf::from("/outside/the/root.ts"),
            ])
            .collect();

        for path in &paths {
            let result = memo.is_symlinked_with(path, |_| {
                panic!("Known symlink state must never probe the filesystem");
            });
            assert_eq!(
                result,
                is_symlinked_path_direct(root, path),
                "{}",
                path.display()
            );
        }
    }

    #[test]
    fn symlinked_project_root_does_not_mark_files_below_root_as_symlinked() {
        let dir = tempfile::tempdir().expect("create temp dir");
        let real_root = dir.path().join("real-project");
        let linked_root = dir.path().join("linked-project");
        std::fs::create_dir_all(real_root.join("src")).expect("create src");
        std::fs::write(real_root.join("src/a.ts"), CODE).expect("write a");
        std::fs::write(real_root.join("src/b.ts"), CODE).expect("write b");
        std::os::unix::fs::symlink(&real_root, &linked_root).expect("symlink root");

        let config = fallow_config::FallowConfig::default().resolve(
            linked_root,
            fallow_config::OutputFormat::Json,
            1,
            true,
            true,
            None,
        );
        let session =
            crate::session::AnalysisSession::from_resolved_config(config).expect("open session");
        assert!(
            !session.discovery().symlinks().has_symlinks(),
            "a symlinked project root itself must not record symlinks below root"
        );

        let analysis = session.find_duplication_with_defaults(&super::tests::config(true), None);
        assert_eq!(analysis.report.stats.total_files, 2);
        assert_eq!(
            analysis.report.clone_groups.len(),
            1,
            "real files under a symlinked project root must still be analyzed"
        );
        for instance in &analysis.report.clone_groups[0].instances {
            assert!(!instance.is_symlink);
        }
    }

    #[test]
    fn session_duplication_uses_discovered_symlinks_for_file_symlink_filtering_and_marking() {
        let dir = tempfile::tempdir().expect("create temp dir");
        let root = dunce::canonicalize(dir.path()).expect("canonical root");
        let src = root.join("src");
        std::fs::create_dir_all(&src).expect("create src");
        std::fs::write(src.join("real.ts"), CODE).expect("write real");
        std::os::unix::fs::symlink(src.join("real.ts"), src.join("link.ts")).expect("file symlink");
        std::fs::write(src.join("copy.ts"), OTHER).expect("write copy");
        std::fs::write(src.join("copy2.ts"), OTHER).expect("write copy2");

        let config = fallow_config::FallowConfig::default().resolve(
            root.clone(),
            fallow_config::OutputFormat::Json,
            1,
            true,
            true,
            None,
        );
        let session =
            crate::session::AnalysisSession::from_resolved_config(config).expect("open session");
        assert!(session.discovery().symlinks().has_symlinks());

        let ignored = session.find_duplication_with_defaults(&super::tests::config(true), None);
        assert_eq!(ignored.report.stats.total_files, 3);
        assert_eq!(
            instances(&ignored.report, &root),
            vec![vec![
                ("src/copy.ts".to_owned(), false),
                ("src/copy2.ts".to_owned(), false),
            ]]
        );

        let included = session.find_duplication_with_defaults(&super::tests::config(false), None);
        let mut groups = instances(&included.report, &root);
        groups.sort();
        assert_eq!(
            groups,
            vec![
                vec![
                    ("src/copy.ts".to_owned(), false),
                    ("src/copy2.ts".to_owned(), false),
                ],
                vec![
                    ("src/link.ts".to_owned(), true),
                    ("src/real.ts".to_owned(), false),
                ],
            ]
        );
    }
}
