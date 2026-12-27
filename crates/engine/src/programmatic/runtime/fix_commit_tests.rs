use std::cell::Cell;

use super::*;
#[cfg(unix)]
use crate::fix_plan::{FileEdits, classify_source};

#[cfg(unix)]
#[test]
fn two_paths_to_one_target_are_not_written() {
    let dir = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(dir.path()).unwrap();
    let real = root.join("real.ts");
    let link = root.join("link.ts");
    let original = b"export default function Home() { return null; }\nexport const helper = 1;\n";
    std::fs::write(&real, original).unwrap();
    std::os::unix::fs::symlink(&real, &link).unwrap();

    let reader = DiskReader::new(&root, None).unwrap();
    let real_bytes = reader.read(&real).unwrap();
    let link_bytes = reader.read(&link).unwrap();
    let (_, encoding) = classify_source(std::str::from_utf8(&real_bytes).unwrap()).unwrap();
    let plan = EditPlan {
        files: vec![
            FileEdits {
                path: real.clone(),
                before: real_bytes,
                after: b"function Home() { return null; }\nexport const helper = 1;\n".to_vec(),
                encoding,
                edits: Vec::new(),
                fixes: Vec::new(),
            },
            FileEdits {
                path: link,
                before: link_bytes,
                after: b"export default function Home() { return null; }\nconst helper = 1;\n"
                    .to_vec(),
                encoding,
                edits: Vec::new(),
                fixes: Vec::new(),
            },
        ],
        ..EditPlan::default()
    };

    let batch = reader.bind(plan);
    let preview_err = batch.file_edits().unwrap_err();
    assert_eq!(preview_err.kind(), std::io::ErrorKind::InvalidInput);

    let outcome = batch.commit();
    assert!(outcome.written.is_empty());
    assert_eq!(outcome.failed.len(), 1);
    assert_eq!(std::fs::read(&real).unwrap(), original);
}

#[cfg(unix)]
#[test]
fn source_symlink_refuses_entire_batch_while_symlinked_config_is_allowed() {
    let dir = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(dir.path()).unwrap();
    let target = root.join("a.ts");
    let real_src = root.join("real.ts");
    let link_src = root.join("link.ts");
    std::fs::write(&target, "export const gone = 1;\n").unwrap();
    std::fs::write(&real_src, "export { gone } from './a';\n").unwrap();
    std::os::unix::fs::symlink(&real_src, &link_src).unwrap();

    let reader = DiskReader::new(&root, None).unwrap();
    let a_bytes = reader.read(&target).unwrap();
    let link_bytes = reader.read(&link_src).unwrap();
    let (_, a_enc) = classify_source(std::str::from_utf8(&a_bytes).unwrap()).unwrap();
    let (_, link_enc) = classify_source(std::str::from_utf8(&link_bytes).unwrap()).unwrap();
    let plan = EditPlan {
        files: vec![
            FileEdits {
                path: target.clone(),
                before: a_bytes,
                after: b"const gone = 1;\n".to_vec(),
                encoding: a_enc,
                edits: Vec::new(),
                fixes: Vec::new(),
            },
            FileEdits {
                path: link_src.clone(),
                before: link_bytes,
                after: b"export {};\n".to_vec(),
                encoding: link_enc,
                edits: Vec::new(),
                fixes: Vec::new(),
            },
        ],
        ..EditPlan::default()
    };

    let batch = reader.bind(plan);
    let preview_err = batch.file_edits().unwrap_err();
    assert!(preview_err.to_string().contains("symbolic link"));

    let outcome = batch.commit();
    assert!(outcome.written.is_empty());
    assert_eq!(outcome.failed.len(), 1);
    assert_eq!(outcome.failed[0].0, link_src);
    assert_eq!(
        std::fs::read_to_string(&target).unwrap(),
        "export const gone = 1;\n",
        "dependent source file must stay untouched when batch contains a source symlink"
    );
    assert_eq!(
        std::fs::read_to_string(&real_src).unwrap(),
        "export { gone } from './a';\n"
    );

    let real_cfg = root.join("config-target.json");
    let link_cfg = root.join(".fallowrc.json");
    std::fs::write(&real_cfg, "{}\n").unwrap();
    std::os::unix::fs::symlink(&real_cfg, &link_cfg).unwrap();

    let cfg_reader = DiskReader::new(&root, Some(link_cfg.clone())).unwrap();
    let cfg_bytes = cfg_reader.read(&link_cfg).unwrap();
    let (_, cfg_enc) = classify_source(std::str::from_utf8(&cfg_bytes).unwrap()).unwrap();
    let cfg_plan = EditPlan {
        files: vec![FileEdits {
            path: link_cfg.clone(),
            before: cfg_bytes,
            after: b"{\"rules\":{}}\n".to_vec(),
            encoding: cfg_enc,
            edits: Vec::new(),
            fixes: Vec::new(),
        }],
        ..EditPlan::default()
    };

    let cfg_batch = cfg_reader.bind(cfg_plan);
    assert_eq!(cfg_batch.file_edits().unwrap().len(), 1);
    let cfg_outcome = cfg_batch.commit();
    assert!(cfg_outcome.failed.is_empty());
    assert!(cfg_outcome.written.contains(&link_cfg));
    assert_eq!(
        std::fs::read_to_string(&real_cfg).unwrap(),
        "{\"rules\":{}}\n"
    );
    assert!(
        std::fs::symlink_metadata(&link_cfg)
            .unwrap()
            .file_type()
            .is_symlink()
    );
}

#[cfg(unix)]
#[test]
fn duplicate_canonical_target_through_symlinked_dir_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(dir.path()).unwrap();
    std::fs::create_dir_all(root.join("views")).unwrap();
    std::os::unix::fs::symlink(root.join("views"), root.join("pages")).unwrap();
    let real = root.join("views/Home.tsx");
    let aliased = root.join("pages/Home.tsx");
    std::fs::write(&real, "export const a = 1;\n").unwrap();

    let mut plan = CommitBatch::for_root(&root).unwrap();
    plan.stage(real.clone(), b"const a = 1;\n".to_vec());
    plan.stage(aliased, b"export const a = 2;\n".to_vec());

    let preview_err = plan.file_edits().unwrap_err();
    assert!(preview_err.to_string().contains("resolve to the same file"));

    let outcome = plan.commit();
    assert!(outcome.written.is_empty());
    assert_eq!(outcome.failed.len(), 1);
    assert_eq!(
        std::fs::read_to_string(&real).unwrap(),
        "export const a = 1;\n"
    );
}

#[test]
fn rename_failure_restores_written_targets() {
    let dir = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(dir.path()).unwrap();
    let cache_dir = root.join(".fallow");
    let a = root.join("a.ts");
    let b = root.join("b.ts");
    std::fs::write(&a, "original_a\n").unwrap();
    std::fs::write(&b, "original_b\n").unwrap();

    let mut plan = CommitBatch::for_root(&root).unwrap();
    plan.stage(a.clone(), b"new_a\n".to_vec());
    plan.stage(b.clone(), b"new_b\n".to_vec());

    let outcome = plan
        .commit_when_with_hooks(
            Some(&cache_dir),
            || false,
            || true,
            PersistHooks {
                signal_stopped: || false,
                persist_entry: |requested: &Path, handle, resolved: &Path, noclobber| {
                    if requested == b {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::PermissionDenied,
                            "simulated rename failure",
                        ));
                    }
                    persist_staged_entry(requested, handle, resolved, noclobber)
                },
                after_persist: |_: &Path, _| true,
            },
        )
        .unwrap();

    assert!(outcome.written.is_empty());
    assert_eq!(outcome.failed.len(), 1);
    assert_eq!(outcome.failed[0].0, b);
    assert_eq!(std::fs::read_to_string(&a).unwrap(), "original_a\n");
    assert_eq!(std::fs::read_to_string(&b).unwrap(), "original_b\n");
    assert!(
        !cache_dir.join("fix-journal").exists(),
        "clean rollback must remove the fix journal"
    );
}

#[test]
fn signal_stop_between_renames_rolls_back_written_targets() {
    let dir = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(dir.path()).unwrap();
    let cache_dir = root.join(".fallow");
    let a = root.join("a.ts");
    let b = root.join("b.ts");
    std::fs::write(&a, "original_a\n").unwrap();
    std::fs::write(&b, "original_b\n").unwrap();

    let mut plan = CommitBatch::for_root(&root).unwrap();
    plan.stage(a.clone(), b"new_a\n".to_vec());
    plan.stage(b.clone(), b"new_b\n".to_vec());

    let stopped = Cell::new(false);
    let outcome = plan
        .commit_when_with_hooks(
            Some(&cache_dir),
            || false,
            || true,
            PersistHooks {
                signal_stopped: || stopped.get(),
                persist_entry: persist_staged_entry,
                after_persist: |path: &Path, _index| {
                    if path == a {
                        stopped.set(true);
                    }
                    true
                },
            },
        )
        .unwrap();

    assert!(outcome.written.is_empty());
    assert_eq!(outcome.failed.len(), 1);
    assert_eq!(outcome.failed[0].0, b);
    assert_eq!(outcome.failed[0].1.kind(), std::io::ErrorKind::Interrupted);
    assert_eq!(std::fs::read_to_string(&a).unwrap(), "original_a\n");
    assert_eq!(std::fs::read_to_string(&b).unwrap(), "original_b\n");
    assert!(!cache_dir.join("fix-journal").exists());
}

#[test]
fn target_changed_between_renames_is_preserved() {
    let dir = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(dir.path()).unwrap();
    let cache_dir = root.join(".fallow");
    let a = root.join("a.ts");
    let b = root.join("b.ts");
    std::fs::write(&a, "original_a\n").unwrap();
    std::fs::write(&b, "original_b\n").unwrap();

    let mut plan = CommitBatch::for_root(&root).unwrap();
    plan.stage(a.clone(), b"new_a\n".to_vec());
    plan.stage(b.clone(), b"new_b\n".to_vec());

    let outcome = plan
        .commit_when_with_hooks(
            Some(&cache_dir),
            || false,
            || true,
            PersistHooks {
                signal_stopped: || false,
                persist_entry: persist_staged_entry,
                after_persist: |path: &Path, _index| {
                    if path == a {
                        std::fs::write(&b, "external_edit_b\n").unwrap();
                    }
                    true
                },
            },
        )
        .unwrap();

    assert!(outcome.written.is_empty());
    assert_eq!(outcome.failed.len(), 1);
    assert_eq!(outcome.failed[0].0, b);
    assert_eq!(std::fs::read_to_string(&a).unwrap(), "original_a\n");
    assert_eq!(std::fs::read_to_string(&b).unwrap(), "external_edit_b\n");
    assert!(!cache_dir.join("fix-journal").exists());
}

#[test]
fn created_file_is_removed_on_rollback() {
    let dir = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(dir.path()).unwrap();
    let cache_dir = root.join(".fallow");
    let created = root.join("a-created.json");
    let existing = root.join("b-existing.ts");
    std::fs::write(&existing, "original_b\n").unwrap();

    let mut plan = CommitBatch::for_root(&root).unwrap();
    plan.stage(created.clone(), b"{\"rules\":{}}\n".to_vec());
    plan.stage(existing.clone(), b"new_b\n".to_vec());

    let outcome = plan
        .commit_when_with_hooks(
            Some(&cache_dir),
            || false,
            || true,
            PersistHooks {
                signal_stopped: || false,
                persist_entry: |requested: &Path, handle, resolved: &Path, noclobber| {
                    if requested == existing {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::PermissionDenied,
                            "simulated rename failure",
                        ));
                    }
                    persist_staged_entry(requested, handle, resolved, noclobber)
                },
                after_persist: |_: &Path, _| true,
            },
        )
        .unwrap();

    assert!(outcome.written.is_empty());
    assert_eq!(outcome.failed.len(), 1);
    assert_eq!(outcome.failed[0].0, existing);
    assert!(
        !created.exists(),
        "created file must be removed on rollback"
    );
    assert_eq!(std::fs::read_to_string(&existing).unwrap(), "original_b\n");
    assert!(!cache_dir.join("fix-journal").exists());
}

#[test]
fn rollback_preserves_externally_modified_files_and_keeps_journal() {
    let dir = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(dir.path()).unwrap();
    let cache_dir = root.join(".fallow");
    let created = root.join("a-created.json");
    let existing = root.join("b-existing.ts");
    let failing = root.join("c-failing.ts");
    std::fs::write(&existing, "original_b\n").unwrap();
    std::fs::write(&failing, "original_c\n").unwrap();

    let mut plan = CommitBatch::for_root(&root).unwrap();
    plan.stage(created.clone(), b"{\"rules\":{}}\n".to_vec());
    plan.stage(existing.clone(), b"new_b\n".to_vec());
    plan.stage(failing.clone(), b"new_c\n".to_vec());

    let outcome = plan
        .commit_when_with_hooks(
            Some(&cache_dir),
            || false,
            || true,
            PersistHooks {
                signal_stopped: || false,
                persist_entry: |requested: &Path, handle, resolved: &Path, noclobber| {
                    if requested == failing {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::PermissionDenied,
                            "simulated rename failure",
                        ));
                    }
                    persist_staged_entry(requested, handle, resolved, noclobber)
                },
                after_persist: |path: &Path, _index| {
                    if path == created {
                        std::fs::write(&created, "{\"rules\":{\"user\":1}}\n").unwrap();
                    } else if path == existing {
                        std::fs::write(&existing, "concurrent_user_edit_b\n").unwrap();
                    }
                    true
                },
            },
        )
        .unwrap();

    assert!(outcome.written.is_empty());
    assert_eq!(outcome.failed.len(), 3);
    assert_eq!(outcome.failed[0].0, failing);
    assert_eq!(outcome.failed[1].0, existing);
    assert_eq!(outcome.failed[2].0, created);
    assert!(
        outcome.failed[1]
            .1
            .to_string()
            .contains("--restore-journal")
    );
    assert!(
        outcome.failed[2]
            .1
            .to_string()
            .contains("--restore-journal")
    );
    assert_eq!(
        std::fs::read_to_string(&created).unwrap(),
        "{\"rules\":{\"user\":1}}\n"
    );
    assert_eq!(
        std::fs::read_to_string(&existing).unwrap(),
        "concurrent_user_edit_b\n"
    );
    assert_eq!(std::fs::read_to_string(&failing).unwrap(), "original_c\n");
    assert!(
        cache_dir.join("fix-journal").exists(),
        "incomplete rollback must retain the fix journal"
    );
}
