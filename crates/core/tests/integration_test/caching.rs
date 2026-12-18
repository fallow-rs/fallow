use std::path::PathBuf;

use super::common::{copy_fixture_tree, create_config, create_config_with_cache, fixture_path};

#[test]
fn source_read_failure_preserves_sparse_file_ids() {
    use fallow_types::discover::{DiscoveredFile, FileId};

    let project = tempfile::tempdir().expect("create project");
    let files = ["a.ts", "b.ts", "c.ts"].map(|name| project.path().join(name));
    for (index, path) in files.iter().enumerate() {
        std::fs::write(path, format!("export const value{index} = {index};\n"))
            .expect("write source");
    }
    let discovered: Vec<DiscoveredFile> = files
        .iter()
        .enumerate()
        .map(|(index, path)| DiscoveredFile {
            id: FileId(u32::try_from(index).expect("test index fits u32")),
            path: path.clone(),
            size_bytes: std::fs::metadata(path).expect("source metadata").len(),
            metadata: None,
        })
        .collect();
    std::fs::remove_file(&files[1]).expect("remove middle source after discovery");

    let result = fallow_core::extract::parse_all_files(&discovered, None, false);

    assert_eq!(
        result
            .modules
            .iter()
            .map(|module| module.file_id)
            .collect::<Vec<_>>(),
        vec![FileId(0), FileId(2)]
    );
    assert_eq!(result.read_failures.len(), 1);
    assert_eq!(result.read_failures[0].file_id, FileId(1));
    assert_eq!(result.read_failures[0].path, files[1]);
    assert!(!result.read_failures[0].error.is_empty());
}

#[cfg(unix)]
#[test]
fn warm_metadata_cache_reports_source_that_becomes_unreadable() {
    use std::os::unix::fs::PermissionsExt;

    use fallow_core::cache::{CacheStore, module_to_cached};
    use fallow_types::discover::{DiscoveredFile, FileId};
    use fallow_types::source_fingerprint::SourceFingerprint;

    let project = tempfile::tempdir().expect("create project");
    let path = project.path().join("cached.ts");
    std::fs::write(&path, "export const cached = 1;\n").expect("write source");
    let metadata = std::fs::metadata(&path).expect("source metadata");
    let discovered = [DiscoveredFile {
        id: FileId(0),
        path: path.clone(),
        size_bytes: metadata.len(),
        metadata: None,
    }];

    let cold = fallow_core::extract::parse_all_files(&discovered, None, false);
    let mut cache = CacheStore::new(std::path::Path::new(""));
    cache.insert(
        &path,
        module_to_cached(
            cold.modules.first().expect("cold parse produces module"),
            SourceFingerprint::from_metadata(&metadata),
            fallow_types::flag_set!(fallow_extract::ParseNeeds {
                CALL_FACTS: true,
                FLAGS: true,
                COMPONENT_CONTRACTS: true,
                SECURITY: true,
            }),
        ),
    );

    let original_mode = metadata.permissions().mode();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o0))
        .expect("make source unreadable");
    let warm = fallow_core::extract::parse_all_files(&discovered, Some(&cache), false);
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(original_mode))
        .expect("restore source permissions");

    assert!(
        warm.modules.is_empty(),
        "stale cached module must not be used"
    );
    assert_eq!(warm.cache_hits, 0);
    assert_eq!(warm.read_failures.len(), 1);
    assert_eq!(warm.read_failures[0].file_id, FileId(0));
    assert_eq!(warm.read_failures[0].path, path);
    assert!(!warm.read_failures[0].error.is_empty());
}

/// Restore the mtime of a rewritten file, then wait until its ctime differs
/// from `ctime_before`. A filesystem with a coarse clock can give the rewrite
/// the same ctime as the first write. The test is about a moved ctime, so it
/// applies the timestamps again until the clock ticks. Windows reports no
/// ctime, so the loop stops at once there.
fn restore_mtime_once_ctime_moves(
    path: &std::path::Path,
    accessed: std::time::SystemTime,
    modified: std::time::SystemTime,
    ctime_before: u64,
) {
    for _ in 0..200 {
        std::fs::OpenOptions::new()
            .write(true)
            .open(path)
            .expect("open source for timestamp restore")
            .set_times(
                std::fs::FileTimes::new()
                    .set_accessed(accessed)
                    .set_modified(modified),
            )
            .expect("restore source timestamps");
        let metadata = std::fs::metadata(path).expect("source metadata after restore");
        let ctime =
            fallow_types::source_fingerprint::SourceFingerprint::from_metadata(&metadata).ctime_ns;
        if ctime == 0 || ctime != ctime_before {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("the ctime of {} did not move", path.display());
}

/// The metadata fast path must not serve a cached module for a file that was
/// rewritten to the same length with its modification time restored.
///
/// `(mtime, size)` is writer-controlled, so this shape is reachable through
/// `touch -r`, a codemod that puts the timestamp back, and a `git checkout` of
/// an equal-length revision. Serving the cached parse here means every
/// downstream verdict describes the previous content.
#[test]
fn warm_metadata_cache_misses_an_equal_length_rewrite_with_a_restored_mtime() {
    use fallow_core::cache::{CacheStore, module_to_cached};
    use fallow_types::discover::{DiscoveredFile, FileId};
    use fallow_types::source_fingerprint::SourceFingerprint;

    let project = tempfile::tempdir().expect("create project");
    let path = project.path().join("api.ts");
    let before = "export const alpha = 1;\n";
    let after = "export const bravo = 1;\n";
    assert_eq!(before.len(), after.len());
    std::fs::write(&path, before).expect("write source");

    let metadata = std::fs::metadata(&path).expect("source metadata");
    let modified = metadata.modified().expect("source mtime");
    let accessed = metadata.accessed().unwrap_or(modified);
    let ctime_before = SourceFingerprint::from_metadata(&metadata).ctime_ns;
    let discovered = [DiscoveredFile {
        id: FileId(0),
        path: path.clone(),
        size_bytes: metadata.len(),
        metadata: None,
    }];

    let cold = fallow_core::extract::parse_all_files(&discovered, None, false);
    let mut cache = CacheStore::new(std::path::Path::new(""));
    cache.insert(
        &path,
        module_to_cached(
            cold.modules.first().expect("cold parse produces module"),
            SourceFingerprint::from_metadata(&metadata),
            fallow_types::flag_set!(fallow_extract::ParseNeeds {
                CALL_FACTS: true,
                FLAGS: true,
                COMPONENT_CONTRACTS: true,
                SECURITY: true,
            }),
        ),
    );

    std::fs::write(&path, after).expect("rewrite source");
    restore_mtime_once_ctime_moves(&path, accessed, modified, ctime_before);
    let rewritten = std::fs::metadata(&path).expect("source metadata after rewrite");
    assert_eq!(rewritten.len(), metadata.len());
    assert_eq!(rewritten.modified().expect("mtime after rewrite"), modified);

    let warm = fallow_core::extract::parse_all_files(&discovered, Some(&cache), false);

    let exports: Vec<String> = warm
        .modules
        .first()
        .expect("warm parse produces module")
        .exports
        .iter()
        .map(|export| export.name.to_string())
        .collect();
    assert_eq!(
        exports,
        vec!["bravo".to_string()],
        "the warm parse must describe the file on disk, not the cached one"
    );
}

#[test]
fn cache_roundtrip() {
    use fallow_core::cache::CacheStore;

    let temp = tempfile::tempdir().expect("create temp dir");
    let temp_dir = temp.path().join("cache");

    let mut store = CacheStore::new(std::path::Path::new(""));
    assert!(store.is_empty());

    let mut module = fallow_extract::ModuleInfo::empty(fallow_types::discover::FileId(0));
    module.content_hash = 12345;
    let cached = fallow_core::cache::module_to_cached(
        &module,
        fallow_types::source_fingerprint::SourceFingerprint::new(0, 0),
        fallow_extract::ParseNeeds::default(),
    );

    store.insert(std::path::Path::new("test.ts"), cached);
    assert_eq!(store.len(), 1);

    store
        .save(
            fallow_io::path_guard::CacheTarget::inside(&temp_dir),
            0,
            fallow_extract::cache::DEFAULT_CACHE_MAX_SIZE,
        )
        .unwrap();
    let loaded = CacheStore::load(
        fallow_io::path_guard::CacheTarget::inside(&temp_dir),
        std::path::Path::new(""),
        0,
        fallow_extract::cache::DEFAULT_CACHE_MAX_SIZE,
    )
    .unwrap();
    assert_eq!(loaded.len(), 1);

    assert!(loaded.get(std::path::Path::new("test.ts"), 12345).is_some());
    assert!(loaded.get(std::path::Path::new("test.ts"), 99999).is_none());
    assert!(
        loaded
            .get(std::path::Path::new("other.ts"), 12345)
            .is_none()
    );
}

#[test]
fn retaining_modules_releases_graph_payload_after_analysis() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let root = dir.path();
    std::fs::create_dir_all(root.join("src")).expect("create src dir");
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"payload-release-fixture","version":"1.0.0"}"#,
    )
    .expect("write package.json");
    std::fs::write(root.join("src/lazy.ts"), "export const lazy = 1;\n")
        .expect("write lazy module");
    std::fs::write(root.join("src/required.ts"), "exports.value = 2;\n")
        .expect("write required module");
    std::fs::write(
        root.join("src/index.ts"),
        r#"
export async function load(flag: boolean) {
  const required = require("./required");
  if (flag) {
    return import("./lazy");
  }
  return required.value;
}
"#,
    )
    .expect("write index module");

    let config = create_config(root.to_path_buf());
    let files = fallow_core::discover::discover_files(&config);
    let parsed = fallow_core::extract::parse_all_files(&files, None, true);
    let parsed_index = parsed
        .modules
        .iter()
        .find(|module| {
            files
                .get(module.file_id.0 as usize)
                .is_some_and(|file| file.path.ends_with("src/index.ts"))
        })
        .expect("parsed index module should exist");
    assert!(!parsed_index.dynamic_imports.is_empty());
    assert!(!parsed_index.require_calls.is_empty());

    let output = crate::common::artifacts(&config, true, false).expect("analysis succeeds");
    let retained_modules = output.modules.expect("retained modules");
    let retained_files = output.files.expect("retained files");
    let retained_index = retained_modules
        .iter()
        .find(|module| {
            retained_files
                .get(module.file_id.0 as usize)
                .is_some_and(|file| file.path.ends_with("src/index.ts"))
        })
        .expect("retained index module should exist");

    assert!(retained_index.dynamic_imports.is_empty());
    assert_eq!(retained_index.dynamic_imports.capacity(), 0);
    assert!(retained_index.require_calls.is_empty());
    assert_eq!(retained_index.require_calls.capacity(), 0);
    assert!(!retained_index.line_offsets.is_empty());
    assert!(!retained_index.complexity.is_empty());
}

#[test]
fn incremental_with_cache_all_hits() {
    let root = fixture_path("basic-project");
    let config = create_config(root);
    let files = fallow_core::discover::discover_files(&config);

    let first = fallow_core::extract::parse_all_files(&files, None, false);
    let mut cache_store = fallow_core::cache::CacheStore::new(std::path::Path::new(""));
    for module in &first.modules {
        if let Some(file) = files.get(module.file_id.0 as usize) {
            cache_store.insert(
                &file.path,
                fallow_core::cache::module_to_cached(
                    module,
                    fallow_types::source_fingerprint::SourceFingerprint::new(0, 0),
                    fallow_types::flag_set!(fallow_extract::ParseNeeds {
                        CALL_FACTS: true,
                        FLAGS: true,
                        COMPONENT_CONTRACTS: true,
                        SECURITY: true,
                    }),
                ),
            );
        }
    }

    let second = fallow_core::extract::parse_all_files(&files, Some(&cache_store), false);
    assert_eq!(second.cache_hits, first.modules.len());
    assert_eq!(second.cache_misses, 0);
    assert_eq!(second.modules.len(), first.modules.len());
}

/// A second complexity-consuming run on an unchanged tree must not reparse.
///
/// `dead-code` parses with `need_complexity == false`, so its cache entries
/// carry no complexity. The entry that `health` then writes has to be stored:
/// while the write-back skipped every entry whose content hash still matched,
/// the complexity a `health` run computed was thrown away every time, and each
/// later `health` run paid a full cold parse forever.
#[test]
fn health_after_dead_code_stops_reparsing_once_complexity_is_cached() {
    let temp = tempfile::tempdir().expect("create temp dir");
    let root = temp.path().join("project");
    copy_fixture_tree(&fixture_path("basic-project"), &root);
    let config = create_config_with_cache(root, temp.path().join("cache"));

    let _ = crate::common::artifacts(&config, false, true).expect("dead-code style run succeeds");
    let first_health =
        crate::common::artifacts(&config, true, true).expect("first complexity run succeeds");
    let second_health =
        crate::common::artifacts(&config, true, true).expect("second complexity run succeeds");

    assert!(
        cache_misses(&first_health) > 0,
        "the first complexity run has no cached complexity to reuse"
    );
    assert_eq!(
        cache_misses(&second_health),
        0,
        "the complexity the first run computed must be cached for the next one"
    );
}

/// A metadata-only touch followed by a complexity-blind run must not strip the
/// complexity a previous run stored.
///
/// The touch makes the metadata fingerprint stale, which sends the write-back
/// down the refresh branch. That branch rewrote the whole entry from the
/// current run's module, and on a `dead-code` run that module's complexity is
/// empty by design, so one touch plus one `dead-code` run degraded a rich cache
/// permanently.
#[test]
fn a_complexity_blind_run_does_not_strip_cached_complexity() {
    let temp = tempfile::tempdir().expect("create temp dir");
    let root = temp.path().join("project");
    copy_fixture_tree(&fixture_path("basic-project"), &root);
    let config = create_config_with_cache(root.clone(), temp.path().join("cache"));

    let _ = crate::common::artifacts(&config, true, true).expect("complexity run succeeds");

    touch_every_source(&root);
    let _ = crate::common::artifacts(&config, false, true).expect("dead-code style run succeeds");

    let health =
        crate::common::artifacts(&config, true, true).expect("complexity run after touch succeeds");
    assert_eq!(
        cache_misses(&health),
        0,
        "a touch plus a complexity-blind run must not force a cold complexity parse"
    );
}

/// A cache entry for a file the current run did not discover must survive when
/// the file is still on disk.
///
/// Discovery scope is per-command: `--production` drops test and story files,
/// `--root` narrows to a subtree. Evicting whatever the current scope did not
/// walk meant one narrow run threw away every entry outside its scope and the
/// next full run reparsed them from cold.
#[test]
fn retain_paths_keeps_entries_for_files_that_still_exist() {
    let project = tempfile::tempdir().expect("create project");
    let discovered_path = project.path().join("discovered.ts");
    let undiscovered_path = project.path().join("out-of-scope.ts");
    let deleted_path = project.path().join("deleted.ts");
    for path in [&discovered_path, &undiscovered_path, &deleted_path] {
        std::fs::write(path, "export const value = 1;\n").expect("write source");
    }
    std::fs::remove_file(&deleted_path).expect("remove source after caching it");

    let mut store = fallow_core::cache::CacheStore::new(std::path::Path::new(""));
    for path in [&discovered_path, &undiscovered_path, &deleted_path] {
        let module = fallow_extract::parse_from_content(
            fallow_types::discover::FileId(0),
            path,
            "export const value = 1;\n",
        );
        store.insert(
            path,
            fallow_core::cache::module_to_cached(
                &module,
                fallow_types::source_fingerprint::SourceFingerprint::new(0, 0),
                fallow_types::flag_set!(fallow_extract::ParseNeeds {
                    CALL_FACTS: true,
                    FLAGS: true,
                    COMPONENT_CONTRACTS: true,
                    SECURITY: true,
                }),
            ),
        );
    }

    let files = vec![fallow_core::discover::DiscoveredFile {
        id: fallow_core::discover::FileId(0),
        path: discovered_path.clone(),
        size_bytes: 1,
        metadata: None,
    }];
    store.retain_paths(&files);

    assert!(
        store.get_by_path_only(&discovered_path).is_some(),
        "a discovered file keeps its entry"
    );
    assert!(
        store.get_by_path_only(&undiscovered_path).is_some(),
        "a file outside this run's scope is not gone, so its entry must survive"
    );
    assert!(
        store.get_by_path_only(&deleted_path).is_none(),
        "a deleted file must lose its entry"
    );
}

fn cache_misses(output: &fallow_engine::dead_code::DeadCodeAnalysisArtifacts) -> usize {
    output
        .timings
        .as_ref()
        .expect("retained trace timings")
        .cache_misses
}

/// Bump every source file's modification time without changing its content.
fn touch_every_source(root: &std::path::Path) {
    let now = std::time::SystemTime::now() + std::time::Duration::from_secs(1);
    for entry in walk_files(root) {
        let handle = std::fs::OpenOptions::new()
            .write(true)
            .open(&entry)
            .expect("open source for touch");
        handle
            .set_times(
                std::fs::FileTimes::new()
                    .set_accessed(now)
                    .set_modified(now),
            )
            .expect("touch source");
    }
}

fn walk_files(dir: &std::path::Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).expect("read dir") {
        let entry = entry.expect("dir entry");
        let path = entry.path();
        if entry.file_type().expect("file type").is_dir() {
            found.extend(walk_files(&path));
        } else {
            found.push(path);
        }
    }
    found
}

fn unused_export_names(
    output: &fallow_engine::dead_code::DeadCodeAnalysisArtifacts,
) -> Vec<(String, String)> {
    let mut names: Vec<(String, String)> = output
        .results
        .unused_exports
        .iter()
        .map(|item| {
            (
                item.export
                    .path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or_default()
                    .to_string(),
                item.export.export_name.clone(),
            )
        })
        .collect();
    names.sort();
    names
}

fn unused_file_names(output: &fallow_engine::dead_code::DeadCodeAnalysisArtifacts) -> Vec<String> {
    let mut names: Vec<String> = output
        .results
        .unused_files
        .iter()
        .map(|item| {
            item.file
                .path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default()
                .to_string()
        })
        .collect();
    names.sort();
    names
}

fn setup_invalidation_project() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let temp = tempfile::tempdir().expect("create temp dir");
    let root = dunce::canonicalize(temp.path())
        .expect("canonical temp root")
        .join("project");
    let cache = temp.path().join("cache");
    std::fs::create_dir_all(root.join("src")).expect("create src dir");
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"cache-invalidation-fixture","version":"1.0.0","main":"src/index.ts","dependencies":{"unused-dep":"1.0.0"}}"#,
    )
    .expect("write package.json");
    std::fs::write(
        root.join("src/index.ts"),
        "import { used } from './lib';\nconsole.log(used);\n",
    )
    .expect("write index.ts");
    std::fs::write(
        root.join("src/lib.ts"),
        "export const used = 1;\nexport const alpha = 2;\n",
    )
    .expect("write lib.ts");
    std::fs::write(root.join("src/orphan.ts"), "export const orphan = 3;\n")
        .expect("write orphan.ts");
    (temp, root, cache)
}

#[test]
fn warm_cache_invalidates_on_changed_file_different_size_and_same_size() {
    let (_temp, root, cache) = setup_invalidation_project();
    let config = create_config_with_cache(root.clone(), cache);

    let initial = crate::common::artifacts(&config, false, true).expect("initial warm run");
    assert_eq!(
        unused_export_names(&initial),
        vec![("lib.ts".to_string(), "alpha".to_string())]
    );

    // Different-size content edit.
    std::fs::write(
        root.join("src/lib.ts"),
        "export const used = 1;\nexport const longerUnusedExport = 2;\n",
    )
    .expect("write different-size edit");
    let after_diff_size =
        crate::common::artifacts(&config, false, true).expect("warm run after diff-size edit");
    let cold_diff_size =
        crate::common::artifacts(&create_config(root.clone()), false, false).expect("cold run");
    assert_eq!(
        unused_export_names(&after_diff_size),
        unused_export_names(&cold_diff_size)
    );
    assert_eq!(
        unused_export_names(&after_diff_size),
        vec![("lib.ts".to_string(), "longerUnusedExport".to_string())]
    );

    // Same-size content edit.
    let before = "export const used = 1;\nexport const alpha = 2;\n";
    let after = "export const used = 1;\nexport const bravo = 2;\n";
    assert_eq!(before.len(), after.len());
    std::fs::write(root.join("src/lib.ts"), before).expect("write before");
    let _ = crate::common::artifacts(&config, false, true).expect("warm run before same-size");

    std::fs::write(root.join("src/lib.ts"), after).expect("write same-size edit");
    let after_same_size =
        crate::common::artifacts(&config, false, true).expect("warm run after same-size edit");
    let cold_same_size =
        crate::common::artifacts(&create_config(root), false, false).expect("cold run");
    assert_eq!(
        unused_export_names(&after_same_size),
        unused_export_names(&cold_same_size)
    );
    assert_eq!(
        unused_export_names(&after_same_size),
        vec![("lib.ts".to_string(), "bravo".to_string())]
    );
}

#[test]
fn warm_cache_invalidates_on_deleted_file() {
    let (_temp, root, cache) = setup_invalidation_project();
    let config = create_config_with_cache(root.clone(), cache);

    let initial = crate::common::artifacts(&config, false, true).expect("initial warm run");
    assert_eq!(unused_file_names(&initial), vec!["orphan.ts".to_string()]);

    std::fs::remove_file(root.join("src/orphan.ts")).expect("delete orphan file");

    let after_delete =
        crate::common::artifacts(&config, false, true).expect("warm run after delete");
    let cold_after_delete =
        crate::common::artifacts(&create_config(root), false, false).expect("cold run");
    assert_eq!(
        unused_file_names(&after_delete),
        unused_file_names(&cold_after_delete)
    );
    assert!(unused_file_names(&after_delete).is_empty());
}

#[test]
fn warm_cache_invalidates_on_changed_config_file() {
    let (_temp, root, cache) = setup_invalidation_project();
    let resolve_from_disk = |root: &std::path::Path, cache_dir: &std::path::Path| {
        let mut config = fallow_config::FallowConfig::load(&root.join(".fallowrc.json"))
            .expect("load config")
            .resolve(
                root.to_path_buf(),
                fallow_config::OutputFormat::Json,
                1,
                false,
                true,
                None,
            );
        config.cache_dir = cache_dir.to_path_buf();
        config
    };

    std::fs::write(root.join(".fallowrc.json"), "{}").expect("write initial config");
    let initial_cfg = resolve_from_disk(&root, &cache);
    let initial = crate::common::artifacts(&initial_cfg, false, true).expect("initial warm run");
    assert_eq!(unused_file_names(&initial), vec!["orphan.ts".to_string()]);

    // Update config to ignore src/orphan.ts.
    std::fs::write(
        root.join(".fallowrc.json"),
        r#"{"ignorePatterns":["src/orphan.ts"]}"#,
    )
    .expect("write updated config");
    let updated_cfg = resolve_from_disk(&root, &cache);
    let after_cfg =
        crate::common::artifacts(&updated_cfg, false, true).expect("warm run after config edit");
    assert!(unused_file_names(&after_cfg).is_empty());
}

#[test]
fn warm_cache_invalidates_on_changed_package_json() {
    let (_temp, root, cache) = setup_invalidation_project();
    let config = create_config_with_cache(root.clone(), cache);

    let initial = crate::common::artifacts(&config, false, true).expect("initial warm run");
    assert_eq!(unused_file_names(&initial), vec!["orphan.ts".to_string()]);

    // Change package.json main to point to src/orphan.ts so it becomes an entry point.
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"cache-invalidation-fixture","version":"1.0.0","main":"src/orphan.ts","dependencies":{"unused-dep":"1.0.0"}}"#,
    )
    .expect("update package.json");

    let after_pkg =
        crate::common::artifacts(&config, false, true).expect("warm run after package.json edit");
    let cold_pkg = crate::common::artifacts(&create_config(root), false, false).expect("cold run");
    assert_eq!(unused_file_names(&after_pkg), unused_file_names(&cold_pkg));
    assert!(
        !unused_file_names(&after_pkg).contains(&"orphan.ts".to_string()),
        "orphan.ts is now the package.json main entry point"
    );
}

#[cfg(unix)]
#[test]
fn warm_cache_invalidates_on_symlink_target_change() {
    let (_temp, root, cache) = setup_invalidation_project();
    let target_a = root.join("src/target_a.ts");
    let target_b = root.join("src/target_b.ts");
    let link = root.join("src/link.ts");

    let content_a = "export const linkAlpha = 1;\n";
    let content_b = "export const linkBravo = 1;\n";
    assert_eq!(content_a.len(), content_b.len());
    std::fs::write(&target_a, content_a).expect("write target_a");
    std::fs::write(&target_b, content_b).expect("write target_b");
    std::os::unix::fs::symlink(&target_a, &link).expect("create symlink");
    std::fs::write(
        root.join("src/index.ts"),
        "import './link';\nimport { used } from './lib';\nconsole.log(used);\n",
    )
    .expect("update index.ts");

    let config = create_config_with_cache(root.clone(), cache);
    // Verify discovery omits trusted metadata for symlinks.
    let discovered = fallow_core::discover::discover_files(&config);
    let link_entry = discovered
        .iter()
        .find(|f| f.path == link)
        .expect("symlink discovered");
    assert!(
        link_entry.metadata.is_none(),
        "symlinks must not carry trusted discovery metadata"
    );

    let initial = crate::common::artifacts(&config, false, true).expect("initial warm run");
    let cold_initial =
        crate::common::artifacts(&create_config(root.clone()), false, false).expect("cold initial");
    assert_eq!(
        unused_export_names(&initial),
        unused_export_names(&cold_initial)
    );
    assert!(
        unused_export_names(&initial)
            .iter()
            .any(|(_, name)| name == "linkAlpha"),
        "initial warm run sees linkAlpha through symlink"
    );

    // Retarget symlink to same-size target_b.
    std::fs::remove_file(&link).expect("remove old symlink");
    std::os::unix::fs::symlink(&target_b, &link).expect("retarget symlink");

    let after_retarget =
        crate::common::artifacts(&config, false, true).expect("warm run after symlink retarget");
    let cold_after_retarget =
        crate::common::artifacts(&create_config(root), false, false).expect("cold run");
    assert_eq!(
        unused_export_names(&after_retarget),
        unused_export_names(&cold_after_retarget)
    );
    assert!(
        unused_export_names(&after_retarget)
            .iter()
            .any(|(_, name)| name == "linkBravo"),
        "warm run must detect retargeted symlink content"
    );
    assert!(
        !unused_export_names(&after_retarget)
            .iter()
            .any(|(_, name)| name == "linkAlpha"),
        "stale linkAlpha export from old symlink target must not persist"
    );
}

#[test]
fn warm_cache_verifies_content_on_unsettled_same_second_edit() {
    let (_temp, root, cache) = setup_invalidation_project();
    let config = create_config_with_cache(root.clone(), cache);

    // Freshly written file is inside TIMESTAMP_SETTLE_WINDOW_NS, so the first
    // cache save stores an unsettled fingerprint (ctime_ns = 0).
    let first = crate::common::artifacts(&config, false, true).expect("initial warm run");
    assert_eq!(
        unused_export_names(&first),
        vec![("lib.ts".to_string(), "alpha".to_string())]
    );

    // Immediately rewrite with same length inside the same second/settle window.
    let before = "export const used = 1;\nexport const alpha = 2;\n";
    let after = "export const used = 1;\nexport const charl = 2;\n";
    assert_eq!(before.len(), after.len());
    std::fs::write(root.join("src/lib.ts"), after).expect("immediate same-size rewrite");

    let second =
        crate::common::artifacts(&config, false, true).expect("warm run after same-second edit");
    let cold = crate::common::artifacts(&create_config(root), false, false).expect("cold run");
    assert_eq!(unused_export_names(&second), unused_export_names(&cold));
    assert_eq!(
        unused_export_names(&second),
        vec![("lib.ts".to_string(), "charl".to_string())]
    );
}

#[cfg(unix)]
#[test]
fn warm_cache_settled_discovery_metadata_hits_unchanged_and_misses_on_edit() {
    use fallow_core::cache::{CacheStore, module_to_cached};
    use fallow_types::source_fingerprint::SourceFingerprint;

    let (_temp, root, _cache) = setup_invalidation_project();
    let config = create_config(root.clone());
    let discovered = fallow_core::discover::discover_files(&config);
    let lib_path = root.join("src/lib.ts");
    let lib_before = discovered
        .iter()
        .find(|f| f.path == lib_path)
        .expect("lib.ts discovered");
    let before_fp = lib_before
        .trusted_discovery_fingerprint()
        .expect("regular world-readable file carries trusted discovery metadata");

    // Seed a settled cache store with real non-zero (mtime, ctime, size) fingerprints.
    let cold = fallow_core::extract::parse_all_files(&discovered, None, false);
    let mut store = CacheStore::new(&root);
    let needs = fallow_types::flag_set!(fallow_extract::ParseNeeds {
        CALL_FACTS: true,
        FLAGS: true,
        COMPONENT_CONTRACTS: true,
        SECURITY: true,
    });
    for module in &cold.modules {
        let file = &discovered[module.file_id.0 as usize];
        let fp = file.trusted_discovery_fingerprint().unwrap_or_else(|| {
            SourceFingerprint::from_metadata(&std::fs::metadata(&file.path).expect("stat"))
        });
        store.insert(&file.path, module_to_cached(module, fp, needs));
    }

    // Unchanged warm parse hits via discovery metadata without reading files.
    let warm_unchanged = fallow_core::extract::parse_all_files(&discovered, Some(&store), false);
    assert_eq!(warm_unchanged.cache_hits, discovered.len());
    assert_eq!(warm_unchanged.cache_misses, 0);
    assert_eq!(warm_unchanged.files_read, 0);
    assert!(fallow_extract::is_metadata_hit(
        &warm_unchanged.metadata_hits,
        lib_before.id
    ));

    // Same-size edit on disk followed by a real discovery walk whose lstat sees
    // the moved timestamp.
    let after = "export const used = 1;\nexport const bravo = 2;\n";
    let meta_before = std::fs::metadata(&lib_path).expect("meta before");
    let accessed = meta_before
        .accessed()
        .unwrap_or_else(|_| meta_before.modified().expect("mtime"));
    let modified = meta_before.modified().expect("mtime");
    std::fs::write(&lib_path, after).expect("write same-size edit");
    restore_mtime_once_ctime_moves(&lib_path, accessed, modified, before_fp.ctime_ns);

    let rediscovered = fallow_core::discover::discover_files(&config);
    let warm_after_edit = fallow_core::extract::parse_all_files(&rediscovered, Some(&store), false);
    assert_eq!(warm_after_edit.cache_misses, 1);
    assert_eq!(warm_after_edit.files_read, 1);
    let lib_after = rediscovered
        .iter()
        .find(|f| f.path == lib_path)
        .expect("lib.ts rediscovered");
    let lib_module = warm_after_edit
        .modules
        .iter()
        .find(|m| m.file_id == lib_after.id)
        .expect("lib.ts module");
    let export_names: Vec<String> = lib_module
        .exports
        .iter()
        .map(|e| e.name.to_string())
        .collect();
    assert!(
        export_names.contains(&"bravo".to_string()),
        "{export_names:?}"
    );
    assert!(
        !export_names.contains(&"alpha".to_string()),
        "{export_names:?}"
    );
}
