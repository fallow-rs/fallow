//! Rename detection across the committed range and the working tree.

use std::path::Path;

use super::{RenamedFile, add_spanning_renames, try_get_renamed_files};

fn run_git(root: &Path, args: &[&str]) {
    let output = crate::git_fixture::fixture_git_command_with_identity(
        root,
        crate::git_fixture::FixtureIdentity::RepositoryConfig,
    )
    .args(args)
    .output()
    .expect("git command");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// A commit that deletes a file and an index that adds it at a new path
/// form one move.
#[test]
fn a_move_across_a_commit_and_the_index_is_a_rename() {
    let repo = tempfile::tempdir().expect("tempdir");
    let root = dunce::canonicalize(repo.path()).expect("canonical root");
    for args in [
        &["init", "--quiet", "-b", "main"][..],
        &["config", "user.email", "test@example.com"][..],
        &["config", "user.name", "Test User"][..],
        &["config", "commit.gpgsign", "false"][..],
    ] {
        run_git(&root, args);
    }
    let content = "export const value = 1;\nexport const other = 2;\n";
    std::fs::write(root.join("a.ts"), content).expect("initial file");
    run_git(&root, &["add", "."]);
    run_git(&root, &["commit", "--quiet", "-m", "base"]);
    run_git(&root, &["branch", "base"]);
    run_git(&root, &["rm", "--quiet", "a.ts"]);
    run_git(&root, &["commit", "--quiet", "-m", "delete"]);
    std::fs::write(root.join("b.ts"), content).expect("moved file");
    run_git(&root, &["add", "b.ts"]);

    assert_eq!(
        try_get_renamed_files(&root, "base").expect("renamed files"),
        vec![RenamedFile {
            from: root.join("a.ts"),
            to: root.join("b.ts")
        }]
    );
}

/// The range queries keep a rename that the spanning diff loses: an
/// unstaged move registered with `git add -N`, and a committed rename whose
/// file a later change rewrites.
#[test]
fn the_range_renames_keep_precedence_over_the_spanning_diff() {
    let repo = tempfile::tempdir().expect("tempdir");
    let root = dunce::canonicalize(repo.path()).expect("canonical root");
    for args in [
        &["init", "--quiet", "-b", "main"][..],
        &["config", "user.email", "test@example.com"][..],
        &["config", "user.name", "Test User"][..],
        &["config", "commit.gpgsign", "false"][..],
    ] {
        run_git(&root, args);
    }
    let content = "export const value = 1;\nexport const other = 2;\n";
    std::fs::write(root.join("a.ts"), content).expect("first file");
    std::fs::write(root.join("c.ts"), content.replace('1', "3")).expect("second file");
    run_git(&root, &["add", "."]);
    run_git(&root, &["commit", "--quiet", "-m", "base"]);
    run_git(&root, &["branch", "base"]);
    run_git(&root, &["mv", "a.ts", "b.ts"]);
    run_git(&root, &["commit", "--quiet", "-m", "rename"]);
    std::fs::write(root.join("b.ts"), "// rewritten\nexport const value = 9;\n").expect("rewrite");
    std::fs::rename(root.join("c.ts"), root.join("d.ts")).expect("unstaged move");
    run_git(&root, &["add", "-N", "d.ts"]);

    let mut renames = try_get_renamed_files(&root, "base").expect("renamed files");
    renames.sort_by(|a, b| a.from.cmp(&b.from));
    assert_eq!(
        renames,
        vec![
            RenamedFile {
                from: root.join("a.ts"),
                to: root.join("b.ts")
            },
            RenamedFile {
                from: root.join("c.ts"),
                to: root.join("d.ts")
            },
        ]
    );
}

/// A spanning move whose working-tree side is a modification: the commit
/// deletes `a.ts` and adds a stub `b.ts`, the working tree restores the
/// text of `a.ts` in `b.ts`.
#[test]
fn a_spanning_move_with_a_modified_destination_is_a_rename() {
    let repo = tempfile::tempdir().expect("tempdir");
    let root = dunce::canonicalize(repo.path()).expect("canonical root");
    for args in [
        &["init", "--quiet", "-b", "main"][..],
        &["config", "user.email", "test@example.com"][..],
        &["config", "user.name", "Test User"][..],
        &["config", "commit.gpgsign", "false"][..],
    ] {
        run_git(&root, args);
    }
    let content = "export const value = 1;\nexport const other = 2;\n";
    std::fs::write(root.join("a.ts"), content).expect("initial file");
    run_git(&root, &["add", "."]);
    run_git(&root, &["commit", "--quiet", "-m", "base"]);
    run_git(&root, &["branch", "base"]);
    run_git(&root, &["rm", "--quiet", "a.ts"]);
    std::fs::write(root.join("b.ts"), "{}\n").expect("stub");
    run_git(&root, &["add", "b.ts"]);
    run_git(&root, &["commit", "--quiet", "-m", "stub"]);
    std::fs::write(root.join("b.ts"), content).expect("restored text");

    assert_eq!(
        try_get_renamed_files(&root, "base").expect("renamed files"),
        vec![RenamedFile {
            from: root.join("a.ts"),
            to: root.join("b.ts")
        }]
    );
}

/// A failed spanning diff keeps the range renames.
#[test]
fn a_failed_spanning_diff_keeps_the_range_renames() {
    let repo = tempfile::tempdir().expect("tempdir");
    let root = dunce::canonicalize(repo.path()).expect("canonical root");
    run_git(&root, &["init", "--quiet", "-b", "main"]);
    let mut renames = vec![RenamedFile {
        from: root.join("a.ts"),
        to: root.join("b.ts"),
    }];
    let before = renames.clone();
    add_spanning_renames(&root, &root, "no-such-ref", &mut renames);
    assert_eq!(renames, before);
}
