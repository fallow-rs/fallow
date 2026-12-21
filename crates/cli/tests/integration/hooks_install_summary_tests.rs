//! Human summary lines of `fallow setup hooks install --target agent`.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests use expect to keep fixture setup concise"
)]

use std::path::Path;

use crate::common::{CommandOutput, run_fallow_raw_with_env};

fn install_agent_hooks(root: &Path, args: &[&str]) -> CommandOutput {
    let root_str = root.to_str().expect("UTF-8 tempdir");
    let home = root.join("home");
    std::fs::create_dir_all(&home).expect("create home");
    let mut full = vec![
        "setup", "hooks", "install", "--target", "agent", "--root", root_str,
    ];
    full.extend_from_slice(args);
    run_fallow_raw_with_env(&full, &[("HOME", home.to_str().expect("UTF-8 home"))])
}

fn summary_line<'a>(output: &'a CommandOutput, path: &str) -> &'a str {
    output
        .stderr
        .lines()
        .find(|line| line.trim_start().starts_with(path))
        .unwrap_or_else(|| panic!("no {path} line in stderr: {}", output.stderr))
}

#[test]
fn gitignore_line_reports_no_change_when_entry_exists() {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(dir.path().join(".gitignore"), "node_modules/\n.claude/\n")
        .expect("write .gitignore");

    let output = install_agent_hooks(dir.path(), &["--agent", "claude", "--gitignore-claude"]);

    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    let line = summary_line(&output, ".gitignore");
    assert!(!line.contains("added"), "line: {line:?}");
    assert!(line.contains("unchanged"), "line: {line:?}");
    assert_eq!(
        std::fs::read_to_string(dir.path().join(".gitignore")).expect("read .gitignore"),
        "node_modules/\n.claude/\n"
    );
}

#[test]
fn gitignore_line_reports_added_when_entry_is_new() {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(dir.path().join(".gitignore"), "node_modules/\n").expect("write .gitignore");

    let output = install_agent_hooks(dir.path(), &["--agent", "claude", "--gitignore-claude"]);

    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    let line = summary_line(&output, ".gitignore");
    assert!(line.contains(".claude/ added"), "line: {line:?}");
}

#[test]
fn codex_dry_run_says_would_create_for_the_hook_config() {
    let dir = tempfile::tempdir().expect("tempdir");

    let output = install_agent_hooks(dir.path(), &["--agent", "codex", "--dry-run"]);

    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    let line = summary_line(&output, ".codex/hooks.json");
    assert!(line.ends_with("would create"), "line: {line:?}");
    assert!(!dir.path().join(".codex/hooks.json").exists());
}

#[test]
fn gitignore_dry_run_says_would_add_and_writes_nothing() {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(dir.path().join(".gitignore"), "node_modules/\n").expect("write .gitignore");

    let output = install_agent_hooks(
        dir.path(),
        &["--agent", "claude", "--gitignore-claude", "--dry-run"],
    );

    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    let line = summary_line(&output, ".gitignore");
    assert!(line.ends_with("would add .claude/"), "line: {line:?}");
    assert_eq!(
        std::fs::read_to_string(dir.path().join(".gitignore")).expect("read .gitignore"),
        "node_modules/\n"
    );
}

fn init_git_repo() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    std::fs::write(root.join("package.json"), r#"{"name":"hook-json-test"}"#).expect("pkg");
    let status = crate::common::git_command(root)
        .args(["init", "-q"])
        .status()
        .expect("git init");
    assert!(status.success());
    dir
}

fn run_git_hooks(root: &Path, args: &[&str]) -> CommandOutput {
    let root_str = root.to_str().expect("UTF-8 root");
    let mut full = vec!["--root", root_str];
    full.extend_from_slice(args);
    crate::common::run_fallow_raw_with_clean_git(&full)
}

#[test]
fn git_hooks_json_install_and_idempotent_repeat() {
    let dir = init_git_repo();
    let root = dir.path();

    let preview = run_git_hooks(
        root,
        &[
            "--format",
            "json",
            "--quiet",
            "setup",
            "hooks",
            "install",
            "--target",
            "git",
            "--dry-run",
        ],
    );
    assert_eq!(preview.code, 0, "stderr: {}", preview.stderr);
    assert!(preview.stderr.is_empty(), "stderr: {}", preview.stderr);
    let preview_json = crate::common::parse_json(&preview);
    assert_eq!(preview_json["kind"], "hooks-install");
    assert_eq!(preview_json["protocol_version"], 1);
    assert_eq!(preview_json["schema_version"], 1);
    assert_eq!(preview_json["target"], "git");
    assert_eq!(preview_json["dry_run"], true);
    assert_eq!(preview_json["outcome"], "created");
    assert_eq!(preview_json["path"], ".git/hooks/pre-commit");
    assert!(!root.join(".git/hooks/pre-commit").exists());

    let apply = run_git_hooks(
        root,
        &[
            "--format", "json", "--quiet", "setup", "hooks", "install", "--target", "git",
        ],
    );
    assert_eq!(apply.code, 0, "stderr: {}", apply.stderr);
    assert!(apply.stderr.is_empty(), "stderr: {}", apply.stderr);
    let apply_json = crate::common::parse_json(&apply);
    assert_eq!(apply_json["dry_run"], false);
    assert_eq!(apply_json["outcome"], "created");
    assert!(root.join(".git/hooks/pre-commit").is_file());

    let repeat_preview = run_git_hooks(
        root,
        &[
            "--format",
            "json",
            "--quiet",
            "setup",
            "hooks",
            "install",
            "--target",
            "git",
            "--dry-run",
        ],
    );
    assert_eq!(repeat_preview.code, 0, "stderr: {}", repeat_preview.stderr);
    assert!(repeat_preview.stderr.is_empty());
    assert_eq!(
        crate::common::parse_json(&repeat_preview)["outcome"],
        "unchanged"
    );

    let repeat_human = run_git_hooks(
        root,
        &["setup", "hooks", "install", "--target", "git", "--dry-run"],
    );
    assert_eq!(repeat_human.code, 0, "stderr: {}", repeat_human.stderr);
    assert!(
        repeat_human
            .stderr
            .contains("unchanged (already installed)"),
        "stderr: {}",
        repeat_human.stderr
    );
    assert!(
        !repeat_human.stderr.contains("already exists"),
        "must not refuse identical managed hook: {}",
        repeat_human.stderr
    );

    let repeat_apply = run_git_hooks(
        root,
        &[
            "--format", "json", "--quiet", "setup", "hooks", "install", "--target", "git",
        ],
    );
    assert_eq!(repeat_apply.code, 0, "stderr: {}", repeat_apply.stderr);
    assert!(repeat_apply.stderr.is_empty());
    assert_eq!(
        crate::common::parse_json(&repeat_apply)["outcome"],
        "unchanged"
    );
}

#[test]
fn git_hooks_json_refuses_edited_and_foreign_hooks() {
    let dir = init_git_repo();
    let root = dir.path();
    let apply = run_git_hooks(
        root,
        &[
            "--format", "json", "--quiet", "setup", "hooks", "install", "--target", "git",
        ],
    );
    assert_eq!(apply.code, 0, "stderr: {}", apply.stderr);

    let hook_path = root.join(".git/hooks/pre-commit");
    let original = std::fs::read_to_string(&hook_path).expect("read hook");
    let edited = format!("{original}# custom user step\n");
    std::fs::write(&hook_path, &edited).expect("edit hook");

    let refused = run_git_hooks(
        root,
        &[
            "--format", "json", "--quiet", "setup", "hooks", "install", "--target", "git",
        ],
    );
    assert_eq!(
        refused.code, 2,
        "stdout: {} stderr: {}",
        refused.stdout, refused.stderr
    );
    assert!(refused.stderr.is_empty(), "stderr: {}", refused.stderr);
    let refused_json = crate::common::parse_json(&refused);
    assert_eq!(refused_json["error"], true);
    assert_eq!(refused_json["exit_code"], 2);
    assert_eq!(std::fs::read_to_string(&hook_path).expect("read"), edited);

    std::fs::write(&hook_path, "#!/bin/sh\necho foreign\n").expect("write foreign");
    let foreign_refused = run_git_hooks(
        root,
        &[
            "--format", "json", "--quiet", "setup", "hooks", "install", "--target", "git",
        ],
    );
    assert_eq!(foreign_refused.code, 2);
    assert!(foreign_refused.stderr.is_empty());
    assert_eq!(crate::common::parse_json(&foreign_refused)["error"], true);
}

#[test]
fn git_hooks_json_uninstall_preview_apply_and_repeat() {
    let dir = init_git_repo();
    let root = dir.path();
    let apply = run_git_hooks(
        root,
        &[
            "--format", "json", "--quiet", "setup", "hooks", "install", "--target", "git",
        ],
    );
    assert_eq!(apply.code, 0, "stderr: {}", apply.stderr);
    let hook_path = root.join(".git/hooks/pre-commit");

    let uninstall_preview = run_git_hooks(
        root,
        &[
            "--format",
            "json",
            "--quiet",
            "setup",
            "hooks",
            "uninstall",
            "--target",
            "git",
            "--dry-run",
        ],
    );
    assert_eq!(
        uninstall_preview.code, 0,
        "stderr: {}",
        uninstall_preview.stderr
    );
    assert!(uninstall_preview.stderr.is_empty());
    let up_json = crate::common::parse_json(&uninstall_preview);
    assert_eq!(up_json["kind"], "hooks-uninstall");
    assert_eq!(up_json["dry_run"], true);
    assert_eq!(up_json["outcome"], "removed");
    assert!(hook_path.exists());

    let uninstall_apply = run_git_hooks(
        root,
        &[
            "--format",
            "json",
            "--quiet",
            "setup",
            "hooks",
            "uninstall",
            "--target",
            "git",
        ],
    );
    assert_eq!(
        uninstall_apply.code, 0,
        "stderr: {}",
        uninstall_apply.stderr
    );
    assert!(uninstall_apply.stderr.is_empty());
    assert_eq!(
        crate::common::parse_json(&uninstall_apply)["outcome"],
        "removed"
    );
    assert!(!hook_path.exists());

    let uninstall_repeat = run_git_hooks(
        root,
        &[
            "--format",
            "json",
            "--quiet",
            "setup",
            "hooks",
            "uninstall",
            "--target",
            "git",
        ],
    );
    assert_eq!(
        uninstall_repeat.code, 0,
        "stderr: {}",
        uninstall_repeat.stderr
    );
    assert!(uninstall_repeat.stderr.is_empty());
    assert_eq!(
        crate::common::parse_json(&uninstall_repeat)["outcome"],
        "not_present"
    );
}

fn run_agent_hooks_json(root: &Path, home: &Path, args: &[&str]) -> CommandOutput {
    let root_str = root.to_str().expect("UTF-8 root");
    let home_str = home.to_str().expect("UTF-8 home");
    let mut full = vec![
        "--format", "json", "--quiet", "--root", root_str, "setup", "hooks",
    ];
    full.extend_from_slice(args);
    run_fallow_raw_with_env(&full, &[("HOME", home_str)])
}

#[test]
fn agent_hooks_json_install_repeat_and_refusal() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    let home = root.join("home");
    std::fs::create_dir_all(&home).expect("create home");

    let preview = run_agent_hooks_json(
        root,
        &home,
        &[
            "install",
            "--target",
            "agent",
            "--agent",
            "claude",
            "--dry-run",
        ],
    );
    assert_eq!(preview.code, 0, "stderr: {}", preview.stderr);
    assert!(preview.stderr.is_empty(), "stderr: {}", preview.stderr);
    let preview_json = crate::common::parse_json(&preview);
    assert_eq!(preview_json["kind"], "hooks-install");
    assert_eq!(preview_json["protocol_version"], 1);
    assert_eq!(preview_json["schema_version"], 1);
    assert_eq!(preview_json["target"], "agent");
    assert_eq!(preview_json["dry_run"], true);
    let entries = preview_json["entries"].as_array().expect("entries");
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0]["outcome"], "created");
    assert_eq!(entries[1]["outcome"], "created");
    assert!(!root.join(".claude").exists());

    let apply = run_agent_hooks_json(
        root,
        &home,
        &["install", "--target", "agent", "--agent", "claude"],
    );
    assert_eq!(apply.code, 0, "stderr: {}", apply.stderr);
    assert!(apply.stderr.is_empty());
    assert_eq!(crate::common::parse_json(&apply)["dry_run"], false);
    assert!(root.join(".claude/settings.json").is_file());
    assert!(root.join(".claude/hooks/fallow-gate.sh").is_file());

    let repeat = run_agent_hooks_json(
        root,
        &home,
        &["install", "--target", "agent", "--agent", "claude"],
    );
    assert_eq!(repeat.code, 0, "stderr: {}", repeat.stderr);
    assert!(repeat.stderr.is_empty());
    let repeat_entries = crate::common::parse_json(&repeat)["entries"]
        .as_array()
        .expect("entries")
        .clone();
    assert!(
        repeat_entries
            .iter()
            .all(|entry| entry["outcome"] == "unchanged"),
        "repeat install must report unchanged: {repeat_entries:?}"
    );

    std::fs::write(
        root.join(".claude/hooks/fallow-gate.sh"),
        "#!/bin/sh\necho custom\n",
    )
    .expect("overwrite with foreign script");
    let refused = run_agent_hooks_json(
        root,
        &home,
        &["install", "--target", "agent", "--agent", "claude"],
    );
    assert_eq!(refused.code, 2);
    assert!(refused.stderr.is_empty());
    assert_eq!(crate::common::parse_json(&refused)["error"], true);
}

#[test]
fn agent_hooks_json_uninstall_preview_and_apply() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    let home = root.join("home");
    std::fs::create_dir_all(&home).expect("create home");

    let apply = run_agent_hooks_json(
        root,
        &home,
        &["install", "--target", "agent", "--agent", "claude"],
    );
    assert_eq!(apply.code, 0, "stderr: {}", apply.stderr);

    let uninstall_preview = run_agent_hooks_json(
        root,
        &home,
        &[
            "uninstall",
            "--target",
            "agent",
            "--agent",
            "claude",
            "--dry-run",
        ],
    );
    assert_eq!(
        uninstall_preview.code, 0,
        "stderr: {}",
        uninstall_preview.stderr
    );
    assert!(uninstall_preview.stderr.is_empty());
    let up_json = crate::common::parse_json(&uninstall_preview);
    assert_eq!(up_json["kind"], "hooks-uninstall");
    assert_eq!(up_json["dry_run"], true);
    assert!(root.join(".claude/hooks/fallow-gate.sh").is_file());

    let uninstall_apply = run_agent_hooks_json(
        root,
        &home,
        &["uninstall", "--target", "agent", "--agent", "claude"],
    );
    assert_eq!(
        uninstall_apply.code, 0,
        "stderr: {}",
        uninstall_apply.stderr
    );
    assert!(uninstall_apply.stderr.is_empty());
    assert_eq!(
        crate::common::parse_json(&uninstall_apply)["kind"],
        "hooks-uninstall"
    );
    assert!(!root.join(".claude/hooks/fallow-gate.sh").exists());
}
