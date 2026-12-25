//! The read-set oracle of the graph cache.
//!
//! A cold run records each path that import resolution reads (see
//! `fallow_graph::read_trace`). For each recorded path, the oracle changes
//! the path in the way that the read can see, runs a warm analysis, and
//! checks that the graph cache key changed: the run rewrote
//! `graph-cache.bin`.
//!
//! - A content read: the oracle changes the content.
//! - An existence read of a file that exists: the oracle deletes the file.
//! - An existence read of a missing path: the oracle creates a file, or a
//!   directory for a directory check.
//!
//! The oracle skips these paths:
//!
//! - an existing directory, and a missing path below an existing file;
//! - a path below `__fallow_ws_self_resolve__`, the directory name that the
//!   resolver uses for a synthetic importer of a workspace package.
//!
//! The key does not walk `node_modules`. It reads the lockfiles and install
//! markers that a package manager writes on each install. So a path below
//! `<dir>/node_modules` is covered when a change to one of these files in
//! `<dir>` or above it changes the key. When no such file exists, no package
//! manager installed into `<dir>`, and the write is out of the model.

use std::path::{Component, Path, PathBuf};

use fallow_graph::read_trace::{ReadKind, ReadRecorder};
use rustc_hash::{FxHashMap, FxHashSet};

use super::project::Project;
use super::templates::{BUN, DENO, NODE, Step, Template, apply};

/// The files that a package manager rewrites on each install, relative to
/// the directory that holds `node_modules`. This is the model of an install,
/// so it is written out here and not taken from the code under test.
const INSTALL_STATE_FILES: [&str; 11] = [
    "package-lock.json",
    "npm-shrinkwrap.json",
    "pnpm-lock.yaml",
    "yarn.lock",
    "bun.lock",
    "bun.lockb",
    "deno.lock",
    "node_modules/.package-lock.json",
    "node_modules/.pnpm/lock.yaml",
    "node_modules/.yarn-state.yml",
    "node_modules/.yarn-integrity",
];

/// The perturbation that the oracle applies to one recorded path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Perturbation {
    AppendContent,
    Delete,
    CreateFile,
    CreateDir,
}

/// A recorded path that the cache key does not cover.
#[derive(Debug)]
struct Gap {
    path: String,
    kinds: Vec<ReadKind>,
    perturbation: Perturbation,
    /// The warm run after the change gave other results than the
    /// cache-free run.
    stale: bool,
}

/// Record the reads of a cold run, then check each read against the key.
fn assert_key_covers_read_set(name: &str, template: &Template, setup: &[Step]) {
    let mut project = Project::new(template.files);
    for step in setup {
        apply(&mut project, *step);
    }
    let recorder = ReadRecorder::start(project.scope());
    run_analysis(&project);
    let events = recorder.finish();
    assert!(
        project.graph_cache_bytes().is_some(),
        "{name}: the cold run must persist graph-cache.bin"
    );

    let reads = group_reads(&project, &events);
    assert!(
        reads
            .keys()
            .any(|path| path.ends_with("src/util.ts") || path.ends_with("main.ts")),
        "{name}: the recorder must see the resolver read a source file, got {:?}",
        reads.keys().collect::<Vec<_>>()
    );

    let baseline = project.cache_snapshot();
    let unchanged = project.graph_cache_bytes();
    run_analysis(&project);
    assert_eq!(
        project.graph_cache_bytes(),
        unchanged,
        "{name}: a warm run with no change must keep graph-cache.bin, or a rewrite proves nothing"
    );
    let mut proxies: FxHashMap<PathBuf, bool> = FxHashMap::default();
    let mut gaps = Vec::new();
    let mut checked = 0usize;
    for (path, kinds) in &reads {
        let Some(perturbation) = perturbation_for(path, kinds) else {
            continue;
        };
        checked += 1;
        if key_changes_after(&project, &baseline, path, perturbation) {
            continue;
        }
        if let Some(owner) = node_modules_owner(path) {
            let covered = *proxies
                .entry(owner.clone())
                .or_insert_with(|| install_state_keys_cache(&project, &baseline, &owner));
            if covered {
                continue;
            }
        }
        gaps.push(Gap {
            path: display_path(&project, path),
            kinds: sorted(kinds),
            perturbation,
            stale: stale_after(&project, &baseline, path, perturbation),
        });
    }
    assert!(checked > 0, "{name}: the oracle checked no recorded read");
    assert!(
        gaps.is_empty(),
        "{name}: the graph cache key does not cover these resolver reads:\n{}",
        gaps.iter()
            .map(|gap| format!(
                "  {} {:?} after {:?}, stale result: {}",
                gap.path, gap.kinds, gap.perturbation, gap.stale
            ))
            .collect::<Vec<_>>()
            .join("\n")
    );
}

fn sorted(kinds: &FxHashSet<ReadKind>) -> Vec<ReadKind> {
    let mut kinds: Vec<ReadKind> = kinds.iter().copied().collect();
    kinds.sort_unstable();
    kinds
}

fn run_analysis(project: &Project) {
    fallow_engine::session::AnalysisSession::from_resolved_config(project.config(false))
        .unwrap()
        .analyze_dead_code()
        .expect("analysis succeeds");
}

/// Group the events by path, spelled below the non-canonical scope, and drop
/// the reads of the cache directories.
fn group_reads(
    project: &Project,
    events: &[fallow_graph::read_trace::ReadEvent],
) -> std::collections::BTreeMap<PathBuf, FxHashSet<ReadKind>> {
    let scope = project.scope();
    let canonical_scope = dunce::canonicalize(scope).unwrap_or_else(|_| scope.to_path_buf());
    let mut reads: std::collections::BTreeMap<PathBuf, FxHashSet<ReadKind>> =
        std::collections::BTreeMap::new();
    for event in events {
        let Some(relative) = event
            .path
            .strip_prefix(scope)
            .or_else(|_| event.path.strip_prefix(&canonical_scope))
            .ok()
        else {
            continue;
        };
        if relative.starts_with("cache") || relative.starts_with("cold-cache") {
            continue;
        }
        reads
            .entry(scope.join(relative))
            .or_default()
            .insert(event.kind);
    }
    reads
}

fn perturbation_for(path: &Path, kinds: &FxHashSet<ReadKind>) -> Option<Perturbation> {
    let synthetic = path
        .components()
        .any(|component| component == Component::Normal(SELF_RESOLVE_DIR.as_ref()));
    if synthetic || path.is_dir() || !platform_can_hold(path) {
        return None;
    }
    if path.is_file() {
        return Some(if kinds.contains(&ReadKind::Content) {
            Perturbation::AppendContent
        } else {
            Perturbation::Delete
        });
    }
    if path.ancestors().skip(1).any(Path::is_file) {
        return None;
    }
    Some(if kinds.contains(&ReadKind::Dir) {
        Perturbation::CreateDir
    } else {
        Perturbation::CreateFile
    })
}

/// Whether the file system can hold a file at `path`. Windows refuses
/// `<>:"|?*` in a file name, so a probe of a bundler query import such as
/// `pkg/file.mjs?url` names a file that no Windows project can contain, and
/// the oracle cannot create it.
fn platform_can_hold(path: &Path) -> bool {
    if !cfg!(windows) {
        return true;
    }
    path.components().all(|component| match component {
        Component::Normal(name) => !name
            .to_string_lossy()
            .chars()
            .any(|c| matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*')),
        _ => true,
    })
}

/// The directory name of the synthetic importer for a workspace package.
const SELF_RESOLVE_DIR: &str = "__fallow_ws_self_resolve__";

/// Apply `perturbation` again and compare a warm run with a cache-free run.
fn stale_after(
    project: &Project,
    baseline: &[(PathBuf, Vec<u8>)],
    path: &Path,
    perturbation: Perturbation,
) -> bool {
    let undo = perturb(path, perturbation);
    let stale = project.observe_warm() != project.observe_cold();
    undo.restore();
    project.restore_cache(baseline);
    stale
}

/// Apply `perturbation` to `path`, run a warm analysis, and undo both the
/// change and the cache write. Return whether the run rewrote the graph
/// cache, which it does only when the key changed.
fn key_changes_after(
    project: &Project,
    baseline: &[(PathBuf, Vec<u8>)],
    path: &Path,
    perturbation: Perturbation,
) -> bool {
    let undo = perturb(path, perturbation);
    let before = project.graph_cache_bytes();
    run_analysis(project);
    let changed = before != project.graph_cache_bytes();
    undo.restore();
    project.restore_cache(baseline);
    changed
}

/// The state to put back after one perturbation.
enum Undo {
    Content(PathBuf, Vec<u8>, std::time::SystemTime),
    Remove(PathBuf),
}

impl Undo {
    fn restore(self) {
        match self {
            Self::Content(path, bytes, modified) => {
                std::fs::write(&path, bytes).expect("restore file");
                std::fs::OpenOptions::new()
                    .write(true)
                    .open(&path)
                    .and_then(|file| {
                        file.set_times(
                            std::fs::FileTimes::new()
                                .set_accessed(modified)
                                .set_modified(modified),
                        )
                    })
                    .expect("restore file times");
            }
            Self::Remove(path) => {
                if path.is_dir() {
                    std::fs::remove_dir_all(&path).expect("remove created dir");
                } else {
                    std::fs::remove_file(&path).expect("remove created file");
                }
            }
        }
    }
}

fn perturb(path: &Path, perturbation: Perturbation) -> Undo {
    match perturbation {
        Perturbation::AppendContent | Perturbation::Delete => {
            let bytes = std::fs::read(path).expect("read recorded file");
            let modified = std::fs::metadata(path)
                .and_then(|metadata| metadata.modified())
                .expect("recorded file time");
            if perturbation == Perturbation::Delete {
                std::fs::remove_file(path).expect("delete recorded file");
            } else {
                let mut next = bytes.clone();
                next.extend_from_slice(b"\n ");
                std::fs::write(path, next).expect("change recorded file");
            }
            Undo::Content(path.to_path_buf(), bytes, modified)
        }
        Perturbation::CreateFile | Perturbation::CreateDir => {
            let top = first_missing_ancestor(path);
            if perturbation == Perturbation::CreateDir {
                std::fs::create_dir_all(path).expect("create probed dir");
            } else {
                std::fs::create_dir_all(path.parent().expect("parent")).expect("create parent");
                std::fs::write(path, probe_content(path)).expect("create probed file");
            }
            Undo::Remove(top)
        }
    }
}

/// The outermost directory or file that a creation of `path` adds.
fn first_missing_ancestor(path: &Path) -> PathBuf {
    let mut top = path.to_path_buf();
    for ancestor in path.ancestors().skip(1) {
        if ancestor.exists() {
            break;
        }
        top = ancestor.to_path_buf();
    }
    top
}

fn probe_content(path: &Path) -> &'static str {
    let is_json = path
        .extension()
        .is_some_and(|extension| extension == "json" || extension == "jsonc");
    if is_json {
        "{}\n"
    } else {
        "export const probe = 1;\n"
    }
}

/// The directory that holds the outermost `node_modules` of `path`.
fn node_modules_owner(path: &Path) -> Option<PathBuf> {
    let mut owner = PathBuf::new();
    for component in path.components() {
        if component == Component::Normal("node_modules".as_ref()) {
            return Some(owner);
        }
        owner.push(component);
    }
    None
}

/// True when no package manager installed into `owner`, or when a change to
/// one of its install state files changes the key.
fn install_state_keys_cache(
    project: &Project,
    baseline: &[(PathBuf, Vec<u8>)],
    owner: &Path,
) -> bool {
    let scope = project.scope();
    let state_files: Vec<PathBuf> = owner
        .ancestors()
        .take_while(|dir| dir.starts_with(scope))
        .flat_map(|dir| INSTALL_STATE_FILES.iter().map(move |name| dir.join(name)))
        .filter(|file| file.is_file())
        .collect();
    state_files.is_empty()
        || state_files
            .iter()
            .any(|file| key_changes_after(project, baseline, file, Perturbation::AppendContent))
}

fn display_path(project: &Project, path: &Path) -> String {
    path.strip_prefix(project.scope())
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

#[test]
fn graph_cache_key_covers_node_workspace_reads() {
    assert_key_covers_read_set("node workspace", &NODE, &[]);
}

#[test]
fn graph_cache_key_covers_reads_after_an_npm_install() {
    assert_key_covers_read_set(
        "node workspace after npm install",
        &NODE,
        &[Step::ToggleNpmInstall, Step::ToggleLibExports],
    );
}

#[test]
fn graph_cache_key_covers_bun_reads() {
    assert_key_covers_read_set("bun project", &BUN, &[Step::ToggleBunInstall]);
}

#[test]
fn graph_cache_key_covers_deno_reads() {
    assert_key_covers_read_set("deno project", &DENO, &[Step::ToggleDenoInstall]);
}

#[test]
fn graph_cache_key_covers_reads_of_files_that_discovery_does_not_list() {
    assert_key_covers_read_set(
        "node workspace with files at missed candidate paths",
        &NODE,
        &[
            Step::ToggleExtensionlessUtil,
            Step::ToggleDataJson,
            Step::ToggleBuildOutput,
        ],
    );
}

#[test]
fn parent_probe_reuses_the_graph_until_the_missing_target_appears() {
    let mut project = Project::new(&[
        ("package.json", r#"{"main":"index.ts"}"#),
        ("index.ts", "import './bin/../dist/missing';\n"),
        ("bin/keep", ""),
    ]);
    let run = |project: &Project| {
        let output =
            fallow_engine::session::AnalysisSession::from_resolved_config(project.config(false))
                .unwrap()
                .analyze_dead_code_with_artifacts(false, true)
                .unwrap();
        let timings = output.timings.unwrap();
        let work = (
            timings.counters.resolve_specifier_calls,
            timings.graph_cache_rejection,
        );
        (work, serde_json::to_value(output.results).unwrap())
    };
    let ((calls, _), original) = run(&project);
    assert!(calls > 0);
    assert!(project.graph_cache_bytes().is_some());
    let warm = [run(&project).0, run(&project).0];
    assert_eq!(warm, [(0, None); 2]);

    project.write("dist/missing", "export {};\n");
    let ((calls, rejection), edited) = run(&project);
    assert!(calls > 0);
    assert_eq!(
        rejection,
        Some(fallow_types::cache_rejection::CacheRejection::FingerprintChanged)
    );
    assert_ne!(edited, original, "the new file must change the analysis");
    assert_eq!(edited, project.observe_cold().analysis);
    assert_eq!(run(&project), ((0, None), edited));
}

const MONOREPO: &str = r#"{"name":"root","private":true,"workspaces":["packages/*"]}"#;
const PRESET_CHILD: &str = r#"{"extends":"preset/base.json"}"#;

/// One run of the dead-code analysis: the calls into the resolver, the reason
/// why the run stored no graph cache, and the results.
fn run_with_timings(
    project: &Project,
) -> (
    u64,
    Option<fallow_types::cache_rejection::GraphCacheSkip>,
    serde_json::Value,
) {
    let output =
        fallow_engine::session::AnalysisSession::from_resolved_config(project.config(false))
            .unwrap()
            .analyze_dead_code_with_artifacts(false, true)
            .unwrap();
    let timings = output.timings.unwrap();
    (
        timings.counters.resolve_specifier_calls,
        timings.graph_cache_skip,
        serde_json::to_value(output.results).unwrap(),
    )
}

/// Two workspaces extend one preset package, and only `docs` has it installed.
fn preset_monorepo() -> Project {
    Project::new(&[
        ("package.json", MONOREPO),
        (
            "packages/docs/package.json",
            r#"{"name":"docs","main":"src/index.ts"}"#,
        ),
        ("packages/docs/tsconfig.json", PRESET_CHILD),
        ("packages/docs/src/index.ts", "import './used';\n"),
        ("packages/docs/src/used.ts", "export {};\n"),
        (
            "packages/docs/node_modules/preset/package.json",
            r#"{"name":"preset"}"#,
        ),
        ("packages/docs/node_modules/preset/base.json", "{}"),
        (
            "packages/lib/package.json",
            r#"{"name":"lib","main":"src/index.ts"}"#,
        ),
        ("packages/lib/tsconfig.json", PRESET_CHILD),
        (
            "packages/lib/src/index.ts",
            "import '#dep';\nimport './used';\n",
        ),
        ("packages/lib/src/used.ts", "export {};\n"),
        ("packages/lib/src/dep.ts", "export {};\n"),
    ])
}

#[test]
fn a_directory_extends_keeps_the_graph_cache_and_keys_the_parent() {
    let mut project = Project::new(&[
        ("package.json", r#"{"main":"src/index.ts"}"#),
        (
            "tsconfig.json",
            r#"{"extends":"./config/ts/tsconfig.json"}"#,
        ),
        ("config/ts/tsconfig.json", r#"{"extends":".."}"#),
        // TypeScript uses this field. The resolver reads `tsconfig.json`.
        ("config/package.json", r#"{"tsconfig":"other.json"}"#),
        ("config/other.json", "{}"),
        (
            "config/tsconfig.json",
            r#"{"compilerOptions":{"paths":{"@/*":["../src/a/*"]}}}"#,
        ),
        ("src/index.ts", "import '@/x';\n"),
        ("src/a/x.ts", "export {};\n"),
        ("src/b/x.ts", "export {};\n"),
    ]);
    let (calls, skip, original) = run_with_timings(&project);
    assert!(calls > 0);
    assert_eq!(skip, None);
    assert_eq!(run_with_timings(&project), (0, None, original.clone()));

    project.write(
        "config/tsconfig.json",
        r#"{"compilerOptions":{"paths":{"@/*":["../src/b/*"]}}}"#,
    );
    let (calls, _, edited) = run_with_timings(&project);
    assert!(calls > 0, "an edit of the parent must miss the cache");
    assert_ne!(edited, original, "the edit must change the findings");
    assert_eq!(edited, project.observe_cold().analysis);
}

#[test]
fn a_preset_that_one_workspace_lacks_keeps_the_graph_cache_until_its_install() {
    let mut project = preset_monorepo();
    let (calls, skip, original) = run_with_timings(&project);
    assert!(calls > 0);
    assert_eq!(skip, None);
    assert_eq!(run_with_timings(&project), (0, None, original.clone()));

    project.write(
        "packages/lib/node_modules/preset/base.json",
        r##"{"compilerOptions":{"paths":{"#dep":["../../src/dep.ts"]}}}"##,
    );
    let (calls, _, installed) = run_with_timings(&project);
    assert!(calls > 0, "the new package must miss the cache");
    assert_ne!(installed, original, "the preset must change the findings");
    assert_eq!(installed, project.observe_cold().analysis);
}

/// A package can get its config without an install marker: a build step
/// writes the file, or a new copy appears closer to the config. The new files
/// of each case change no install marker. Only the last case stores no graph.
#[test]
fn a_config_that_appears_in_a_preset_package_gives_the_cache_free_result() {
    const OUTSIDE: &str = "the main field names a file outside the root and each package";
    let base = [
        ("package.json", MONOREPO),
        (
            "packages/docs/package.json",
            r#"{"name":"docs","main":"src/index.ts"}"#,
        ),
        ("packages/docs/src/index.ts", "import '@/x';\n"),
        ("packages/docs/src/a/x.ts", "export {};\n"),
        ("packages/docs/src/b/x.ts", "export {};\n"),
        (
            "packages/lib/package.json",
            r#"{"name":"lib","main":"src/index.ts"}"#,
        ),
        ("packages/lib/tsconfig.json", r#"{"extends":"preset"}"#),
        ("packages/lib/src/index.ts", "export {};\n"),
    ];
    let manifest = r#"{"name":"preset","main":"generated.json"}"#;
    let new_config = r#"{"compilerOptions":{"paths":{"@/*":["../../src/b/*"]}}}"#;
    let cases = [
        (
            "the main field names a file that a build creates",
            vec![
                ("packages/docs/tsconfig.json", r#"{"extends":"preset"}"#),
                ("packages/docs/node_modules/preset/package.json", manifest),
                (
                    "packages/docs/node_modules/preset/tsconfig.json",
                    r#"{"compilerOptions":{"paths":{"@/*":["../../src/a/*"]}}}"#,
                ),
            ],
            vec![(
                "packages/docs/node_modules/preset/generated.json",
                new_config,
            )],
        ),
        (
            "the installed package has no such config yet",
            vec![
                (
                    "packages/docs/tsconfig.json",
                    r#"{"extends":"preset/generated.json"}"#,
                ),
                ("packages/docs/node_modules/preset/package.json", manifest),
            ],
            vec![(
                "packages/docs/node_modules/preset/generated.json",
                new_config,
            )],
        ),
        (
            "a parent config in another directory names the package",
            vec![
                (
                    "packages/docs/tsconfig.json",
                    r#"{"extends":"./config/base.json"}"#,
                ),
                // The walk of the cache key does not find `sub/tsconfig.json`, so
                // only the missed path shows the new copy.
                (
                    "packages/docs/config/base.json",
                    r#"{"extends":"preset/sub"}"#,
                ),
            ],
            vec![(
                "packages/docs/config/node_modules/preset/sub/tsconfig.json",
                r#"{"compilerOptions":{"paths":{"@/*":["../../../../src/b/*"]}}}"#,
            )],
        ),
        (
            "the manifest of a subpath selects another config",
            vec![
                ("packages/docs/tsconfig.json", r#"{"extends":"preset/sub"}"#),
                ("packages/docs/node_modules/preset/package.json", "{}"),
                (
                    "packages/docs/node_modules/preset/sub/package.json",
                    r#"{"main":"gone.json"}"#,
                ),
                (
                    "packages/docs/node_modules/preset/sub/other.json",
                    r#"{"compilerOptions":{"paths":{"@/*":["../../../src/b/*"]}}}"#,
                ),
            ],
            vec![(
                "packages/docs/node_modules/preset/sub/package.json",
                r#"{"main":"other.json"}"#,
            )],
        ),
        (
            "the build output with the config has its own manifest",
            vec![
                (
                    "packages/docs/tsconfig.json",
                    r#"{"extends":"preset/base.json"}"#,
                ),
                (
                    "packages/docs/node_modules/preset/package.json",
                    r#"{"exports":{"./base.json":"./dist/base.json"}}"#,
                ),
                (
                    "packages/docs/node_modules/preset/dist/package.json",
                    r#"{"type":"module"}"#,
                ),
                ("packages/docs/node_modules/preset/dist/base.json", "{}"),
            ],
            vec![(
                "packages/docs/node_modules/preset/dist/base.json",
                r#"{"compilerOptions":{"paths":{"@/*":["../../../src/b/*"]}}}"#,
            )],
        ),
        (
            "the manifest of an exported directory selects another config",
            vec![
                (
                    "packages/docs/tsconfig.json",
                    r#"{"extends":["preset/base","preset/dir"]}"#,
                ),
                // The first lookup also reads the manifest in `dist`.
                (
                    "packages/docs/node_modules/preset/package.json",
                    r#"{"exports":{"./base":"./dist/base.json","./dir":"./dist"}}"#,
                ),
                (
                    "packages/docs/node_modules/preset/dist/package.json",
                    r#"{"main":"gone.json"}"#,
                ),
                ("packages/docs/node_modules/preset/dist/base.json", "{}"),
                (
                    "packages/docs/node_modules/preset/dist/other.json",
                    r#"{"compilerOptions":{"paths":{"@/*":["../../../src/b/*"]}}}"#,
                ),
            ],
            vec![(
                "packages/docs/node_modules/preset/dist/package.json",
                r#"{"main":"other.json"}"#,
            )],
        ),
        (
            "the manifest of a directory that the package itself exports",
            vec![
                ("packages/docs/tsconfig.json", r#"{"extends":"docs/cfg"}"#),
                (
                    "packages/docs/package.json",
                    r#"{"name":"docs","main":"src/index.ts","exports":{".":"./src/index.ts","./cfg":"./dist"}}"#,
                ),
                (
                    "packages/docs/dist/package.json",
                    r#"{"main":"../tsconfig.a.json"}"#,
                ),
                (
                    "packages/docs/tsconfig.a.json",
                    r#"{"compilerOptions":{"paths":{"@/*":["./src/a/*"]}}}"#,
                ),
                (
                    "packages/docs/tsconfig.b.json",
                    r#"{"compilerOptions":{"paths":{"@/*":["./src/b/*"]}}}"#,
                ),
            ],
            vec![(
                "packages/docs/dist/package.json",
                r#"{"main":"../tsconfig.b.json"}"#,
            )],
        ),
        (
            "a preset above the root has a config that a build creates",
            vec![
                ("packages/docs/tsconfig.json", r#"{"extends":"preset"}"#),
                ("../node_modules/preset/package.json", manifest),
                (
                    "../node_modules/preset/tsconfig.json",
                    r#"{"compilerOptions":{"paths":{"@/*":["../../project/packages/docs/src/a/*"]}}}"#,
                ),
            ],
            vec![(
                "../node_modules/preset/generated.json",
                r#"{"compilerOptions":{"paths":{"@/*":["../../project/packages/docs/src/b/*"]}}}"#,
            )],
        ),
        (
            "a missing preset appears above the root",
            vec![("packages/docs/tsconfig.json", r#"{"extends":"preset/sub"}"#)],
            vec![(
                "../node_modules/preset/sub/tsconfig.json",
                r#"{"compilerOptions":{"paths":{"@/*":["../../../project/packages/docs/src/b/*"]}}}"#,
            )],
        ),
        (
            "a directory replaces a file with the name of a preset above the root",
            vec![
                ("packages/docs/tsconfig.json", r#"{"extends":"preset/sub"}"#),
                ("../node_modules/preset", ""),
            ],
            vec![(
                "../node_modules/preset/sub/tsconfig.json",
                r#"{"compilerOptions":{"paths":{"@/*":["../../../project/packages/docs/src/b/*"]}}}"#,
            )],
        ),
        (
            "a file replaces a directory with the name in the main field",
            vec![
                ("packages/docs/tsconfig.json", r#"{"extends":"preset"}"#),
                (
                    "packages/docs/node_modules/preset/package.json",
                    r#"{"name":"preset","main":"cfg"}"#,
                ),
                ("packages/docs/node_modules/preset/cfg/readme.md", ""),
            ],
            vec![("packages/docs/node_modules/preset/cfg", new_config)],
        ),
        (
            "a file replaces such a directory of a preset above the root",
            vec![
                ("packages/docs/tsconfig.json", r#"{"extends":"preset"}"#),
                (
                    "../node_modules/preset/package.json",
                    r#"{"name":"preset","main":"cfg"}"#,
                ),
                ("../node_modules/preset/cfg/readme.md", ""),
            ],
            vec![(
                "../node_modules/preset/cfg",
                r#"{"compilerOptions":{"paths":{"@/*":["../../project/packages/docs/src/b/*"]}}}"#,
            )],
        ),
        (
            OUTSIDE,
            vec![
                ("packages/docs/tsconfig.json", r#"{"extends":"preset"}"#),
                (
                    "packages/docs/node_modules/preset/package.json",
                    r#"{"name":"preset","main":"../../../../../generated.json"}"#,
                ),
            ],
            vec![(
                "../generated.json",
                r#"{"compilerOptions":{"paths":{"@/*":["project/packages/docs/src/b/*"]}}}"#,
            )],
        ),
    ];
    for (name, before, after) in cases {
        let files: Vec<_> = base.iter().copied().chain(before).collect();
        let mut project = Project::new(&files);
        let (_, skip, original) = run_with_timings(&project);
        let expected =
            (name == OUTSIDE).then_some(fallow_types::cache_rejection::GraphCacheSkip::UnkeyedPath);
        assert_eq!(skip, expected, "{name}");
        let (calls, _, warm) = run_with_timings(&project);
        assert_eq!(calls == 0, skip.is_none(), "{name}");
        assert_eq!(warm, original, "{name}");
        for (path, content) in after {
            let target = project.path(path);
            if target.is_dir() {
                std::fs::remove_dir_all(&target).unwrap();
            }
            for parent in target.ancestors().filter(|parent| parent.is_file()) {
                std::fs::remove_file(parent).unwrap();
            }
            project.write(path, content);
        }
        let (_, _, edited) = run_with_timings(&project);
        assert_ne!(
            edited, original,
            "{name}: the file must change the findings"
        );
        assert_eq!(edited, project.observe_cold().analysis, "{name}");
    }
}

/// The configs of `a` and `b` are equal, so only the links show each change.
/// The aliases of a preset start at its real directory.
#[cfg(unix)]
#[test]
fn a_changed_link_to_a_preset_gives_the_cache_free_result() {
    use std::os::unix::fs::symlink;

    let config = r#"{"compilerOptions":{"paths":{"@/*":["./src/*"]}}}"#;
    for (name, preset) in [
        ("inside the root", "node_modules/preset"),
        ("above the root", "../node_modules/preset"),
    ] {
        let mut project = Project::new(&[
            ("package.json", r#"{"main":"src/index.ts"}"#),
            ("tsconfig.json", r#"{"extends":"preset"}"#),
            ("src/index.ts", "import '@/x';\n"),
            ("a/src/x.ts", "export {};\n"),
            ("b/src/x.ts", "export {};\n"),
            ("a/tsconfig.json", config),
        ]);
        std::fs::copy(
            project.path("a/tsconfig.json"),
            project.path("b/tsconfig.json"),
        )
        .unwrap();
        for config in ["a/tsconfig.json", "b/tsconfig.json"] {
            let file = std::fs::File::options()
                .write(true)
                .open(project.path(config))
                .unwrap();
            file.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1))
                .unwrap();
        }
        let link = project.path(preset);
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        let point = |link: &std::path::Path, target: &std::path::Path| {
            let _ = std::fs::remove_file(link);
            symlink(target, link).unwrap();
        };
        // The second link is outside the root and outside `node_modules`.
        let hop = project.path("../hop");
        let mut previous = None;
        for (step, first, second) in [
            ("direct", project.path("a"), None),
            ("another target", project.path("b"), None),
            ("a chain", hop.clone(), Some(project.path("a"))),
            ("the end of the chain", hop.clone(), Some(project.path("b"))),
        ] {
            point(&link, &first);
            if let Some(second) = second {
                point(&hop, &second);
            }
            let (_, skip, warm) = run_with_timings(&project);
            assert_eq!(skip, None, "{name}: {step}");
            assert_ne!(
                previous.as_ref(),
                Some(&warm),
                "{name}: {step} must change the findings"
            );
            assert_eq!(warm, project.observe_cold().analysis, "{name}: {step}");
            assert_eq!(
                run_with_timings(&project),
                (0, None, warm.clone()),
                "{name}: {step}"
            );
            previous = Some(warm);
        }

        // The preset is a directory, and only the parent of its config is a link.
        std::fs::remove_file(&link).unwrap();
        project.write(
            &format!("{preset}/tsconfig.json"),
            r#"{"extends":"./base.json"}"#,
        );
        point(&link.join("base.json"), &hop);
        let mut previous = None;
        for target in ["a", "b"] {
            point(&hop, &project.path(target).join("tsconfig.json"));
            let (_, skip, warm) = run_with_timings(&project);
            assert_eq!(skip, None, "{name}: parent in {target}");
            assert_ne!(previous.as_ref(), Some(&warm), "{name}: parent in {target}");
            assert_eq!(warm, project.observe_cold().analysis, "{name}: {target}");
            previous = Some(warm);
        }
        std::fs::remove_dir_all(&link).unwrap();

        // A link replaces a plain directory between the package and the config.
        project.write(
            &format!("{preset}/tsconfig.json"),
            r#"{"extends":"./nested/tsconfig.json"}"#,
        );
        std::fs::create_dir(link.join("nested")).unwrap();
        std::fs::copy(
            project.path("a/tsconfig.json"),
            link.join("nested/tsconfig.json"),
        )
        .unwrap();
        std::fs::File::options()
            .write(true)
            .open(link.join("nested/tsconfig.json"))
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1))
            .unwrap();
        let (_, skip, plain) = run_with_timings(&project);
        assert_eq!(skip, None, "{name}: plain directory");
        std::fs::remove_dir_all(link.join("nested")).unwrap();
        point(&link.join("nested"), &project.path("a"));
        let warm = run_with_timings(&project).2;
        assert_ne!(warm, plain, "{name}: the link must change the findings");
        assert_eq!(warm, project.observe_cold().analysis, "{name}: new link");
        std::fs::remove_dir_all(&link).unwrap();

        // A link keeps its text when a file replaces the directory behind it.
        project.write("../shared/readme.md", "");
        project.write(&format!("{preset}/package.json"), r#"{"main":"cfg"}"#);
        point(&link.join("cfg"), &project.path("../shared"));
        let (_, skip, missing) = run_with_timings(&project);
        assert_eq!(skip, None, "{name}");
        std::fs::remove_dir_all(project.path("../shared")).unwrap();
        project.write(
            "../shared",
            r#"{"compilerOptions":{"paths":{"@/*":["./project/a/src/*"]}}}"#,
        );
        let warm = run_with_timings(&project).2;
        assert_ne!(
            warm, missing,
            "{name}: the new file must change the findings"
        );
        assert_eq!(warm, project.observe_cold().analysis, "{name}");
    }
}

#[test]
fn a_repaired_config_of_a_preset_gives_the_cache_free_result() {
    let mut project = Project::new(&[
        ("package.json", r#"{"main":"src/index.ts"}"#),
        ("tsconfig.json", r#"{"extends":"preset"}"#),
        ("src/index.ts", "import '@/x';\n"),
        ("src/a/x.ts", "export {};\n"),
        (
            "node_modules/preset/package.json",
            r#"{"main":"generated.json"}"#,
        ),
        ("node_modules/preset/generated.json", ""),
    ]);
    std::fs::write(
        project.path("node_modules/preset/generated.json"),
        b"{\"files\":[\"\xff\"]}",
    )
    .unwrap();
    let original = run_with_timings(&project).2;
    project.write(
        "node_modules/preset/generated.json",
        r#"{"compilerOptions":{"paths":{"@/*":["../../src/a/*"]}}}"#,
    );
    let edited = run_with_timings(&project).2;
    assert_ne!(edited, original, "the repair must change the findings");
    assert_eq!(edited, project.observe_cold().analysis);
}

/// `oxc_resolver` accepts these forms of `extends`. The second lookup cannot
/// repeat them.
#[test]
fn a_config_behind_an_unusual_extends_gives_the_cache_free_result() {
    const CONFIG: &str = r#"{"compilerOptions":{"paths":{"@/*":["../../src/a/*"]}}}"#;
    let hidden = r#"{"extends":".base"}"#;
    for (name, extends, before, after) in [
        (
            "a config replaces a directory",
            "preset",
            vec![
                ("node_modules/preset/tsconfig.json", hidden),
                ("node_modules/preset/.base.json/readme.md", ""),
            ],
            ("node_modules/preset/.base.json", CONFIG),
        ),
        (
            "a missing config appears",
            "preset",
            vec![("node_modules/preset/tsconfig.json", hidden)],
            ("node_modules/preset/.base.json", CONFIG),
        ),
        #[cfg(unix)]
        (
            "the manifest of a package with a question mark selects it",
            "?preset",
            vec![
                (
                    "node_modules/?preset/package.json",
                    r#"{"main":"gone.json"}"#,
                ),
                ("node_modules/?preset/other.json", CONFIG),
            ],
            (
                "node_modules/?preset/package.json",
                r#"{"main":"other.json"}"#,
            ),
        ),
    ] {
        let tsconfig = format!(r#"{{"extends":"{extends}"}}"#);
        let mut files = vec![
            ("package.json", r#"{"main":"src/index.ts"}"#),
            ("tsconfig.json", tsconfig.as_str()),
            ("src/index.ts", "import '@/x';\n"),
            ("src/a/x.ts", "export {};\n"),
        ];
        files.extend(before);
        let mut project = Project::new(&files);
        let original = run_with_timings(&project).2;
        let _ = std::fs::remove_dir_all(project.path(after.0));
        project.write(after.0, after.1);
        let edited = run_with_timings(&project).2;
        assert_ne!(edited, original, "{name}: the findings must change");
        assert_eq!(edited, project.observe_cold().analysis, "{name}");
    }
}

#[test]
fn an_uncovered_tsconfig_input_names_the_reason_for_no_graph_cache() {
    let mut project = preset_monorepo();
    // The resolver follows `main`, which the walk of the cache key does not.
    project.write("packages/lib/tsconfig.json", r#"{"extends":"preset"}"#);
    project.write(
        "packages/lib/node_modules/preset/package.json",
        r#"{"name":"preset","main":"other.json"}"#,
    );
    project.write("packages/lib/node_modules/preset/other.json", "{}");
    let expected = Some(
        fallow_types::cache_rejection::GraphCacheSkip::UncoveredTsconfig {
            path: "packages/lib/node_modules/preset/other.json".to_string(),
        },
    );
    for run in ["cold", "second"] {
        let (calls, skip, _) = run_with_timings(&project);
        assert!(calls > 0, "{run}");
        assert_eq!(skip, expected, "{run}");
    }
    assert!(project.graph_cache_bytes().is_none());
}
