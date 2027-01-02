//! Attribution across a branch switch in one checkout, and the credit of a
//! clone group that disappears beside a duplication suppression.

use super::*;
use fallow_engine::git_fixture::fixture_git;

fn repo_on(root: &Path, branch: &str) {
    fixture_git(root, &["init", "-q"]);
    fixture_git(root, &["commit", "--allow-empty", "-qm", "base"]);
    fixture_git(root, &["checkout", "-qb", branch]);
}

fn gate(root: &Path, verdict: AuditVerdict, timestamp: &str) {
    record_v1(
        root,
        &summary(0, 0, 0),
        verdict,
        true,
        None,
        "4.1.0",
        timestamp,
    );
}

#[test]
#[cfg_attr(miri, ignore)]
fn a_branch_switch_credits_no_resolution_and_no_containment() {
    let (_config, dir) = test_env();
    let root = dir.path();
    repo_on(root, "feat/a");
    enable(root).unwrap();
    let a = touch(root, "src/a.ts");
    let b = touch(root, "src/b.ts");
    let finding = |path: &Path| fi(path, "unused-export", "foo");
    let clone = || vec![clone_at("dup:1", &[&a, &b])];
    run(root, &[&a, &b], vec![finding(&a)], clone(), &[], "t0");
    gate(root, AuditVerdict::Fail, "t1");

    fixture_git(root, &["checkout", "-qb", "feat/b"]);
    run(root, &[&a, &b], vec![], vec![], &[], "t2");
    let store = load(root);
    assert_eq!(store.resolved_total, 0);
    assert!(store.containment.is_empty());

    // Control: on one branch, the same runs do earn both credits.
    run(root, &[&a, &b], vec![finding(&a)], clone(), &[], "t3");
    gate(root, AuditVerdict::Fail, "t4");
    run(root, &[&a, &b], vec![], vec![], &[], "t5");
    let store = load(root);
    assert_eq!(store.resolved_total, 2);
    assert_eq!(store.containment.len(), 1);
}

#[test]
#[cfg_attr(miri, ignore)]
fn a_switch_between_detached_commits_credits_no_resolution() {
    let (_config, dir) = test_env();
    let root = dir.path();
    repo_on(root, "feat/a");
    fixture_git(root, &["commit", "--allow-empty", "-qm", "second"]);
    fixture_git(root, &["checkout", "-q", "--detach", "HEAD~1"]);
    enable(root).unwrap();
    let a = touch(root, "src/a.ts");
    run_wp(
        root,
        vec![fi(&a, "unused-export", "foo")],
        vec![],
        &[],
        "t0",
    );
    fixture_git(root, &["checkout", "-q", "--detach", "feat/a"]);
    run_wp(root, vec![], vec![], &[], "t1");
    assert_eq!(load(root).resolved_total, 0);
}

/// The first run after the switch can carry no attribution (`--staged`, or a
/// narrowed run), and a later run can be the first to see a file. Neither may
/// read the findings of the new branch as the move of an earlier resolution.
#[test]
#[cfg_attr(miri, ignore)]
fn findings_of_another_branch_keep_earlier_resolutions() {
    let (_config, dir) = test_env();
    let root = dir.path();
    repo_on(root, "feat/a");
    enable(root).unwrap();
    let a = touch(root, "src/a.ts");
    let b = touch(root, "src/b.ts");
    run(
        root,
        &[&a],
        vec![fi(&a, "unused-export", "foo")],
        vec![],
        &[],
        "t0",
    );
    run(root, &[&a], vec![], vec![], &[], "t1");
    assert_eq!(load(root).resolved_total, 1);

    fixture_git(root, &["checkout", "-qb", "feat/b"]);
    gate(root, AuditVerdict::Pass, "t2");
    run(
        root,
        &[&b],
        vec![fi(&b, "unused-export", "foo")],
        vec![],
        &[],
        "t3",
    );
    let store = load(root);
    assert_eq!(store.resolved_total, 1);
    assert_eq!(store.recent_resolved.len(), 1);
}

#[test]
#[cfg_attr(miri, ignore)]
fn only_a_new_duplication_suppression_marks_a_vanished_clone_as_suppressed() {
    for (before, after, resolved, suppressed) in [
        (true, true, 1, 0),
        (false, true, 0, 1),
        (false, false, 1, 0),
    ] {
        let (_config, dir) = test_env();
        let root = dir.path();
        enable(root).unwrap();
        let a = touch(root, "src/a.ts");
        let b = touch(root, "src/b.ts");
        let marker = [supp(&a, CODE_DUPLICATION_KIND)];
        let supps = |present: bool| if present { &marker[..] } else { &[] };
        run(
            root,
            &[&a, &b],
            vec![],
            vec![clone_at("dup:b", &[&a, &b])],
            supps(before),
            "t0",
        );
        run(root, &[&a, &b], vec![], vec![], supps(after), "t1");
        let store = load(root);
        assert_eq!(
            (store.resolved_total, store.suppressed_total),
            (resolved, suppressed),
            "suppression before: {before}, after: {after}"
        );
    }
}

/// The first run changes only `b`, so `a` enters the store as its partner.
#[test]
#[cfg_attr(miri, ignore)]
fn an_old_suppression_in_an_unchanged_clone_partner_is_not_new_later() {
    let (_config, dir) = test_env();
    let root = dir.path();
    enable(root).unwrap();
    let a = touch(root, "src/a.ts");
    let b = touch(root, "src/b.ts");
    let marker = [supp(&a, CODE_DUPLICATION_KIND)];
    let clone = vec![clone_at("dup:1", &[&a, &b])];
    run(root, &[&b], vec![], clone, &marker, "t0");
    run(root, &[&a, &b], vec![], vec![], &marker, "t1");
    let store = load(root);
    assert_eq!((store.resolved_total, store.suppressed_total), (1, 0));
}

#[test]
#[cfg_attr(miri, ignore)]
fn branch_token_follows_the_checkout_of_each_worktree() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(current_branch_token(dir.path()), None);

    let (first, second) = linked_worktrees(dir.path());
    fixture_git(&first, &["checkout", "-qb", "feat/a"]);
    let oid = fallow_engine::repo_refs::head_sha(&first).unwrap().unwrap();
    std::fs::create_dir(second.join("packages")).unwrap();
    assert_eq!(current_branch_token(&first).as_deref(), Some("feat/a"));
    assert_eq!(
        current_branch_token(&second.join("packages")),
        Some(format!("detached:{oid}"))
    );
    assert_eq!(
        fallow_engine::repo_refs::current_branch_token_from_git(&second),
        Some(format!("detached:{oid}"))
    );

    // A submodule names its git directory with a relative path.
    let submodule = first.join("lib");
    std::fs::create_dir(&submodule).unwrap();
    std::fs::write(submodule.join(".git"), "gitdir: ../.git\n").unwrap();
    assert_eq!(current_branch_token(&submodule).as_deref(), Some("feat/a"));

    // A reftable repository keeps this placeholder in `HEAD`, so git answers.
    fixture_git(&second, &["checkout", "-qb", "feat/b"]);
    assert_eq!(
        impact_identity::branch_token_from_head("ref: refs/heads/.invalid\n"),
        None
    );
    assert_eq!(
        fallow_engine::repo_refs::current_branch_token_from_git(&second).as_deref(),
        Some("feat/b")
    );
}

#[test]
#[cfg_attr(miri, ignore)]
fn suppressed_clone_disappearance_credits_suppressed_not_resolved() {
    let (_config, dir) = test_env();
    let root = dir.path();
    enable(root).unwrap();
    let a = touch(root, "src/a.ts");
    let b = touch(root, "src/b.ts");
    let clone = CloneInput {
        fingerprint: "dup:suppressed".to_owned(),
        instance_paths: vec![a.clone(), b.clone()],
    };
    run(root, &[&a, &b], vec![], vec![clone], &[], "t0");
    // Second run: clone disappears AND a blanket suppression appears on `a`.
    let blanket = ActiveSuppression {
        path: a.clone(),
        kind: None,
        is_file_level: true,
        reason: None,
        comment_line: 1,
        range_end_line: None,
        range_problem: None,
        kind_known: true,
        stale_unchecked: false,
    };
    run(root, &[&a, &b], vec![], vec![], &[blanket], "t1");
    let store = load(root);
    assert_eq!(
        store.suppressed_total, 1,
        "suppressed clone disappearance must count as suppressed"
    );
    assert_eq!(
        store.resolved_total, 0,
        "suppressed clone must not count as resolved"
    );
}
