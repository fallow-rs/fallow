#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests use unwrap and expect to keep fixture setup concise"
)]

//! End-to-end CLI tests for the `fallow fix` apply journal, interrupted-journal
//! guard, `--restore-journal`, and `--discard-journal`.

use std::path::Path;

use fallow_engine::fix_plan::content_hash;
use fallow_engine::programmatic::{
    JournalEntry, JournalEntryState, JournalManifest, root_journal_dir,
};

use crate::common::{apply_fix_plan, parse_json, run_fallow_in_root};

const A_ORIG: &str = "export const usedA = 1;\nexport const unusedA = 2;\n";
const B_ORIG: &str = "export const usedB = 1;\nexport const unusedB = 2;\n";

fn write_two_file_project(root: &Path) {
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"journal-test","private":true,"main":"src/index.ts"}"#,
    )
    .unwrap();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("src/index.ts"),
        "import { usedA } from './a';\nimport { usedB } from './b';\nconsole.log(usedA, usedB);\n",
    )
    .unwrap();
    std::fs::write(root.join("src/a.ts"), A_ORIG).unwrap();
    std::fs::write(root.join("src/b.ts"), B_ORIG).unwrap();
}

/// Write a pending journal representing a mid-batch crash where `src/a.ts` was
/// persisted and `src/b.ts` was still at its pre-apply bytes.
fn seed_interrupted_journal(root: &Path, after_a: &[u8], after_b: &[u8]) {
    let canonical_root = dunce::canonicalize(root).unwrap();
    let run_dir = root_journal_dir(&canonical_root.join(".fallow"), &canonical_root)
        .join("0000000000000001-1-0");
    std::fs::create_dir_all(&run_dir).unwrap();
    std::fs::write(run_dir.join("0000.bak"), A_ORIG.as_bytes()).unwrap();
    std::fs::write(run_dir.join("0001.bak"), B_ORIG.as_bytes()).unwrap();
    let manifest = JournalManifest {
        root: canonical_root,
        entries: vec![
            JournalEntry {
                path: "src/a.ts".into(),
                state: JournalEntryState::Present,
                sha256_before: Some(content_hash(A_ORIG.as_bytes())),
                sha256_after: content_hash(after_a),
                backup_file: Some("0000.bak".to_owned()),
            },
            JournalEntry {
                path: "src/b.ts".into(),
                state: JournalEntryState::Present,
                sha256_before: Some(content_hash(B_ORIG.as_bytes())),
                sha256_after: content_hash(after_b),
                backup_file: Some("0001.bak".to_owned()),
            },
        ],
    };
    std::fs::write(
        run_dir.join("manifest.json"),
        serde_json::to_vec_pretty(&manifest).unwrap(),
    )
    .unwrap();
}

#[test]
fn clean_apply_leaves_no_pending_journal() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_two_file_project(root);

    let out = apply_fix_plan(root, &["--format", "json", "--quiet"]);
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert!(!root.join(".fallow/fix-journal").exists());
}

#[test]
fn pending_journal_blocks_apply_and_restore_journal_recovers_files() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_two_file_project(root);

    let after_a = b"export const usedA = 1;\nconst unusedA = 2;\n";
    let after_b = b"export const usedB = 1;\nconst unusedB = 2;\n";
    seed_interrupted_journal(root, after_a, after_b);
    // Simulate crash after persisting src/a.ts, before src/b.ts.
    std::fs::write(root.join("src/a.ts"), after_a).unwrap();

    // Dry-run preview still works when a pending journal exists.
    let preview = run_fallow_in_root("fix", root, &["--dry-run", "--format", "json", "--quiet"]);
    assert_eq!(preview.code, 0, "{}", preview.stderr);
    let plan_file = root.join("plan.json");
    std::fs::write(&plan_file, &preview.stdout).unwrap();

    // Applying with a pending journal exits 2 and names both recovery commands.
    let blocked = run_fallow_in_root(
        "fix",
        root,
        &[
            "--plan",
            plan_file.to_str().unwrap(),
            "--format",
            "json",
            "--quiet",
        ],
    );
    assert_eq!(
        blocked.code, 2,
        "stdout={} stderr={}",
        blocked.stdout, blocked.stderr
    );
    let combined = format!("{}\n{}", blocked.stdout, blocked.stderr);
    assert!(
        combined.contains("fallow fix --restore-journal"),
        "expected --restore-journal hint: {combined}"
    );
    assert!(
        combined.contains("fallow fix --discard-journal"),
        "expected --discard-journal hint: {combined}"
    );

    // Restoring recovers src/a.ts byte-for-byte, notes src/b.ts already restored, and removes journal.
    let restored = run_fallow_in_root("fix", root, &["--restore-journal", "--format", "json"]);
    assert_eq!(restored.code, 0, "{}", restored.stderr);
    let json = parse_json(&restored);
    assert_eq!(json["action"], "restore_journal");
    assert_eq!(json["restored"], serde_json::json!(["src/a.ts"]));
    assert_eq!(json["already_restored"], serde_json::json!(["src/b.ts"]));
    assert_eq!(json["not_restored"], serde_json::json!([]));
    assert_eq!(
        std::fs::read_to_string(root.join("src/a.ts")).unwrap(),
        A_ORIG
    );
    assert_eq!(
        std::fs::read_to_string(root.join("src/b.ts")).unwrap(),
        B_ORIG
    );
    assert!(!root.join(".fallow/fix-journal").exists());
}

#[test]
fn restore_journal_does_not_overwrite_concurrent_external_edit() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_two_file_project(root);

    let after_a = b"export const usedA = 1;\nconst unusedA = 2;\n";
    let after_b = b"export const usedB = 1;\nconst unusedB = 2;\n";
    seed_interrupted_journal(root, after_a, after_b);
    std::fs::write(root.join("src/a.ts"), after_a).unwrap();
    let external_b = "export const usedB = 1;\nexport const editedByUser = 99;\n";
    std::fs::write(root.join("src/b.ts"), external_b).unwrap();

    let restored = run_fallow_in_root("fix", root, &["--restore-journal", "--format", "json"]);
    assert_eq!(restored.code, 2, "{}", restored.stderr);
    let json = parse_json(&restored);
    assert_eq!(json["restored"], serde_json::json!(["src/a.ts"]));
    assert_eq!(json["not_restored"], serde_json::json!(["src/b.ts"]));
    assert_eq!(
        std::fs::read_to_string(root.join("src/a.ts")).unwrap(),
        A_ORIG
    );
    assert_eq!(
        std::fs::read_to_string(root.join("src/b.ts")).unwrap(),
        external_b
    );
    assert!(root.join(".fallow/fix-journal").exists());
}

#[test]
fn discard_journal_removes_journal_without_modifying_files() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_two_file_project(root);

    let after_a = "export const usedA = 1;\nconst unusedA = 2;\n";
    let after_b = "export const usedB = 1;\nconst unusedB = 2;\n";
    seed_interrupted_journal(root, after_a.as_bytes(), after_b.as_bytes());
    std::fs::write(root.join("src/a.ts"), after_a).unwrap();

    let discarded = run_fallow_in_root("fix", root, &["--discard-journal", "--format", "json"]);
    assert_eq!(discarded.code, 0, "{}", discarded.stderr);
    let json = parse_json(&discarded);
    assert_eq!(json["action"], "discard_journal");
    assert_eq!(json["discarded"], true);
    assert_eq!(json["journal_count"], 1);
    assert!(!root.join(".fallow/fix-journal").exists());
    assert_eq!(
        std::fs::read_to_string(root.join("src/a.ts")).unwrap(),
        after_a
    );
    assert_eq!(
        std::fs::read_to_string(root.join("src/b.ts")).unwrap(),
        B_ORIG
    );
}

#[test]
fn journal_recovery_flags_conflict_with_each_other_and_with_dry_run_or_plan() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_two_file_project(root);

    for (args, expected_flag) in [
        (
            &["--restore-journal", "--discard-journal"][..],
            "--discard-journal",
        ),
        (&["--restore-journal", "--dry-run"][..], "--dry-run"),
        (&["--discard-journal", "--dry-run"][..], "--dry-run"),
        (&["--restore-journal", "--plan", "plan.json"][..], "--plan"),
        (&["--discard-journal", "--plan", "plan.json"][..], "--plan"),
    ] {
        let out = run_fallow_in_root("fix", root, args);
        assert_eq!(out.code, 2, "expected clap conflict exit 2 for {args:?}");
        assert!(
            out.stderr.contains(expected_flag),
            "expected stderr to name {expected_flag} for {args:?}: {}",
            out.stderr
        );
    }

    // Recovery flags reject positional path, --output-file, and non-human/json formats.
    let output_target = root.join("out.txt");
    std::fs::write(&output_target, "keep").unwrap();
    for args in [
        &["--restore-journal", "src/a.ts"][..],
        &["--discard-journal", "src/a.ts"][..],
        &["--discard-journal", "--output-file", "out.txt"][..],
        &["--restore-journal", "--format", "github-summary"][..],
        &["--discard-journal", "--format", "github-summary"][..],
    ] {
        let out = run_fallow_in_root("fix", root, args);
        assert_eq!(
            out.code, 2,
            "expected exit 2 for {args:?}, stderr={}",
            out.stderr
        );
    }
    assert_eq!(std::fs::read_to_string(&output_target).unwrap(), "keep");
}
