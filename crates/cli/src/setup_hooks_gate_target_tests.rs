//! Tests for the trees that the gate audits when a git write is not in the
//! strict form.

use std::path::Path;

use super::{assert_cases, skip_without_tools, two_worktrees};

/// Every other git write audits the session tree, plus each candidate
/// directory that the scan finds and that exists. A command that the scan
/// reads wrong can only add audits, never move the audit to a clean tree.
#[test]
fn gate_audits_the_session_tree_for_other_git_writes() {
    if skip_without_tools() {
        return;
    }
    let trees = two_worktrees();
    let (a, c) = (trees.a.as_path(), trees.c.as_path());
    let bq = trees.b.display().to_string();
    let gone = trees.root.join("gone").display().to_string();
    let a_file = trees.a.join("README.md");
    std::fs::write(&a_file, "readme\n").unwrap();
    let cases: Vec<(&str, String, Vec<&Path>)> = vec![
        (
            "missing target",
            format!("git -C \"{gone}\" commit -m x"),
            vec![a],
        ),
        (
            "file target",
            format!("git -C \"{}\" commit -m x", a_file.display()),
            vec![a],
        ),
        (
            "escaped space",
            format!("git -C {} commit -m x", bq.replace(' ', "\\ ")),
            vec![a, trees.b.as_path()],
        ),
        (
            "quoted -C before another command",
            "git -C \"../../wt b\" commit -m x && echo ok".to_owned(),
            vec![a, trees.b.as_path()],
        ),
        (
            "quoted --git-dir and --work-tree",
            "git --git-dir='../../wt b/.git' --work-tree \"../../wt b\" commit; true".to_owned(),
            vec![a, trees.b.as_path()],
        ),
        (
            "quoted GIT_WORK_TREE",
            "GIT_WORK_TREE=\"../../wt b\" git commit".to_owned(),
            vec![a, trees.b.as_path()],
        ),
        (
            "line continuation inside commit",
            "git com\\\nmit -m x".to_owned(),
            vec![a],
        ),
        (
            "cd and ;",
            format!("cd \"{bq}\"; git commit -m x"),
            // The quoted `cd` target is a candidate.
            vec![a, trees.b.as_path()],
        ),
        (
            "--git-dir and --work-tree",
            "git --git-dir=../../wt-c/.git --work-tree=../../wt-c commit".to_owned(),
            vec![a, c],
        ),
        (
            "-C with a glued redirection",
            "git -C ../../wt-c push>/dev/null".to_owned(),
            vec![a, c],
        ),
        (
            "-C of another git command",
            "git -C ../../wt-c status && git commit".to_owned(),
            vec![a],
        ),
        (
            "cd -",
            "cd ../../wt-c && cd - && git commit".to_owned(),
            // Each `cd` target is a candidate, so the first `cd` adds an audit.
            vec![a, c],
        ),
        (
            "cd ..",
            "cd ../../wt-c/src; cd ..; git commit".to_owned(),
            vec![a, c],
        ),
        (
            "pushd and popd",
            "pushd ../../wt-c; popd; git commit".to_owned(),
            // Like a `cd`, the `pushd` target is a candidate.
            vec![a, c],
        ),
        (
            "cd $OLDPWD",
            "cd \"$OLDPWD\" && git commit".to_owned(),
            vec![a],
        ),
        ("cd ~", "cd ~ && git commit".to_owned(), vec![a]),
        ("bare cd", "cd && git commit".to_owned(), vec![a]),
        (
            "a cd that fails",
            format!("cd \"{gone}\"; git commit"),
            vec![a],
        ),
    ];
    assert_cases(&trees, &cases);
}

/// Quoted words and wrapper options do not hide the tree that a git write
/// names.
#[test]
fn gate_audits_the_tree_that_a_quoted_or_wrapped_write_names() {
    if skip_without_tools() {
        return;
    }
    let trees = two_worktrees();
    let (a, c) = (trees.a.as_path(), trees.c.as_path());
    let cases: Vec<(&str, String, Vec<&Path>)> = vec![
        (
            "quoted -c value with a space",
            "git -C ../../wt-c -c user.name=\"A B\" commit -m x".to_owned(),
            vec![a, c],
        ),
        (
            "quoted -c value with a shell separator",
            "git -c user.name='R&D (Bot)' -c user.email=a@b -C ../../wt-c commit".to_owned(),
            vec![a, c],
        ),
        (
            "quoted git and quoted subcommand",
            "\"git\" -C ../../wt-c 'commit' -m x".to_owned(),
            vec![a, c],
        ),
        (
            "cd before a quoted git",
            "cd ../../wt-c && \"git\" commit -m x; true".to_owned(),
            vec![a, c],
        ),
        (
            "env -C",
            "env -C ../../wt-c X=1 git commit".to_owned(),
            vec![a, c],
        ),
        (
            "env --chdir with a quoted path",
            "env --chdir=\"../../wt b\" git commit".to_owned(),
            vec![a, trees.b.as_path()],
        ),
        (
            "sudo -D",
            "sudo -D ../../wt-c git commit".to_owned(),
            vec![a, c],
        ),
        (
            "sudo -u with a user that has the name git",
            "sudo -u \"git\" git -C ../../wt-c commit".to_owned(),
            vec![a, c],
        ),
        (
            "quoted separator in a -c value and a # in the message",
            "git -C ../../wt-c -c user.name='R&D' commit -m 'fix #12'".to_owned(),
            vec![a, c],
        ),
        (
            "a command that git runs in the other tree",
            "git -C ../../wt-c rebase --exec 'git commit --amend' main".to_owned(),
            vec![a, c],
        ),
        (
            "a second write in a nested command",
            "git commit -m x && bash -c 'git -C ../../wt-c push'".to_owned(),
            vec![a, c],
        ),
        (
            "a here-document of Python with a path with a space",
            "python3 - <<'EOF'\nimport subprocess\nsubprocess.run([\"git\", \"-C\", \"../../wt b\", \"push\"])\nEOF"
                .to_owned(),
            vec![a, trees.b.as_path()],
        ),
        (
            "a rebase in another tree before a commit",
            "git -C ../../wt-c rebase main && git commit -m x".to_owned(),
            vec![a],
        ),
        (
            "subtree push in another tree",
            "git -C ../../wt-c subtree push --prefix=x origin main".to_owned(),
            vec![a, c],
        ),
    ];
    assert_cases(&trees, &cases);
}

/// Shell forms that a simple scan can read wrong still audit the session
/// tree.
#[test]
fn gate_audits_the_session_tree_for_shell_forms() {
    if skip_without_tools() {
        return;
    }
    let trees = two_worktrees();
    let (a, c) = (trees.a.as_path(), trees.c.as_path());
    let cases: Vec<(&str, String, Vec<&Path>)> = vec![
        (
            "ANSI-C quoting",
            "git -C $'../../wt-c' commit".to_owned(),
            vec![a],
        ),
        (
            "escaped quotes",
            "git commit -m \"say \\\"hi\\\"\" && git -C ../../wt-c push".to_owned(),
            vec![a, c],
        ),
        (
            "line continuation",
            "git \\\n  -C ../../wt-c \\\n  commit -m x".to_owned(),
            // A backslash and a new line join the lines, as in bash.
            vec![a, c],
        ),
        (
            "bash -c",
            "bash -c 'git -C ../../wt-c commit -m x'".to_owned(),
            vec![a, c],
        ),
        ("sh -c", "sh -c \"git commit -m x\"".to_owned(), vec![a]),
        ("eval", "eval 'git commit -m x'".to_owned(), vec![a]),
        ("env", "env git -C ../../wt-c commit".to_owned(), vec![a, c]),
        ("command", "command git commit".to_owned(), vec![a]),
        (
            "-C with a substitution",
            "git -C \"$(pwd)\" commit".to_owned(),
            vec![a],
        ),
        (
            "cd ||",
            "cd ../../wt-c || git commit".to_owned(),
            vec![a, c],
        ),
        (
            "subshell",
            "( cd ../../wt-c && git commit ); git push".to_owned(),
            vec![a, c],
        ),
        (
            "GIT_DIR prefix",
            "GIT_DIR=../../wt-c/.git git commit".to_owned(),
            vec![a, c],
        ),
        (
            "GIT_WORK_TREE prefix",
            "GIT_WORK_TREE=../../wt-c git commit".to_owned(),
            vec![a, c],
        ),
        (
            "here-document",
            "git commit -F - <<'EOF'\nit's done\nEOF\ngit -C ../../wt-c push".to_owned(),
            vec![a, c],
        ),
        (
            "write in a substitution",
            "echo \"$(git -C ../../wt-c commit -m x)\"".to_owned(),
            vec![a, c],
        ),
        ("backquotes", "echo `git commit`".to_owned(), vec![a]),
        (
            "pipeline",
            "cd ../../wt-c | git commit".to_owned(),
            vec![a, c],
        ),
        (
            "quoted -c value with a space",
            "git -c \"user.name=Jane Doe\" commit -m update".to_owned(),
            vec![a],
        ),
        (
            "escaped space in a -c value",
            "git -c user.name=Jane\\ Doe commit -m x".to_owned(),
            vec![a],
        ),
        (
            "two -c options, the first quoted",
            "git -c 'user.name=Jane Doe' -c core.x=y push".to_owned(),
            vec![a],
        ),
        ("expanded subcommand", "git $SUB".to_owned(), vec![a]),
        ("comment", "ls # git push".to_owned(), vec![a]),
    ];
    assert_cases(&trees, &cases);
}
