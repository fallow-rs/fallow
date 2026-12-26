#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

use std::fs;
use std::path::{Path, PathBuf};

use crate::common::run_fallow_raw_with_env;

fn agent_temp_dir(suffix: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("fallow-agent-test-{}-{suffix}", std::process::id()));
    if dir.exists() {
        let _ = fs::remove_dir_all(&dir);
    }
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("package.json"),
        r#"{"name": "agent-test", "main": "index.ts"}"#,
    )
    .unwrap();
    let shipped = dir.join("node_modules/fallow/skills/fallow");
    fs::create_dir_all(&shipped).unwrap();
    fs::create_dir_all(dir.join("node_modules/.bin")).unwrap();
    fs::write(
        dir.join("node_modules/.bin/fallow-mcp"),
        "#!/bin/sh\nexit 0\n",
    )
    .unwrap();
    fs::write(
        dir.join("node_modules/fallow/package.json"),
        r#"{"name": "fallow", "version": "0.0.0-test"}"#,
    )
    .unwrap();
    fs::write(
        shipped.join("SKILL.md"),
        "---\nname: fallow\ndescription: Test skill.\nlicense: MIT\n---\n\n# Shipped\n",
    )
    .unwrap();
    let status = crate::common::git_command(&dir)
        .args(["init", "-q"])
        .status()
        .unwrap();
    assert!(status.success());
    dunce::canonicalize(&dir).unwrap()
}

fn run_agent(root: &Path, home: &Path, args: &[&str]) -> crate::common::CommandOutput {
    let root_str = root.to_str().unwrap();
    let mut full: Vec<&str> = vec!["setup", "agent"];
    full.extend_from_slice(args);
    full.extend_from_slice(&["--root", root_str, "--format", "json"]);
    run_fallow_raw_with_env(
        &full,
        &[
            ("HOME", home.to_str().unwrap()),
            ("CLAUDECODE", ""),
            ("CODEX_THREAD_ID", ""),
            ("CURSOR_AGENT", ""),
            ("OPENCODE", ""),
            ("GEMINI_CLI", ""),
            ("COPILOT_CLI", ""),
            ("XDG_CONFIG_HOME", ""),
            ("COPILOT_HOME", ""),
            ("CODEX_HOME", ""),
        ],
    )
}

/// The hooks that `fallow setup agent install` writes run the local `fallow`
/// package. Without a fallow config, those hooks are the only use of the
/// `fallow` devDependency, so dead-code must not report it as unused.
#[test]
fn installed_agent_hooks_credit_the_fallow_dev_dependency() {
    let dir = agent_temp_dir("hook-credit");
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    fs::write(
        dir.join("package.json"),
        r#"{"name": "agent-test", "main": "index.js", "devDependencies": {"fallow": "3.40.0", "other-tool": "1.0.0"}}"#,
    )
    .unwrap();
    fs::write(dir.join("index.js"), "export const a = 1;\n").unwrap();
    let install = run_agent(
        &dir,
        &home,
        &[
            "install",
            "--approve",
            "--harness",
            "claude",
            "--harness",
            "codex",
            "--without",
            "mcp",
        ],
    );
    assert_eq!(install.code, 0, "stderr: {}", install.stderr);
    assert!(dir.join(".claude/settings.json").is_file());
    assert!(dir.join(".codex/hooks.json").is_file());

    let output =
        crate::common::run_fallow_in_root("dead-code", &dir, &["--format", "json", "--quiet"]);
    let json = crate::common::parse_analysis(&output);
    let unused: Vec<&str> = json["unused_dev_dependencies"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|dep| dep["package_name"].as_str())
        .collect();
    assert_eq!(unused, vec!["other-tool"]);
    let _ = fs::remove_dir_all(&dir);
}

fn tree(root: &Path) -> Vec<String> {
    let mut paths: Vec<String> = Vec::new();
    fn walk(base: &Path, dir: &Path, out: &mut Vec<String>) {
        for entry in fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            if entry.file_name() == ".git" {
                continue;
            }
            if path.is_dir() {
                walk(base, &path, out);
            } else {
                let rel = path
                    .strip_prefix(base)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                let bytes = fs::read(&path).unwrap();
                out.push(format!("{rel}:{}", bytes.len()));
            }
        }
    }
    walk(root, root, &mut paths);
    paths.sort();
    paths
}

#[test]
fn install_dry_run_writes_nothing_and_reports_the_plan() {
    let dir = agent_temp_dir("dry-run");
    let home = dir.join("home");
    fs::create_dir_all(dir.join(".claude")).unwrap();
    fs::create_dir_all(&home).unwrap();
    let before = tree(&dir);

    let output = run_agent(&dir, &home, &["install", "--dry-run"]);
    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    let json = crate::common::parse_json(&output);
    assert_eq!(json["mode"], "install");
    assert_eq!(json["dry_run"], true);
    assert_eq!(json["harnesses"], serde_json::json!(["claude"]));
    assert_eq!(json["detected"], true);
    let steps = json["steps"].as_array().unwrap();
    assert!(
        steps
            .iter()
            .any(|s| s["path"] == "AGENTS.md" && s["status"] == "written")
    );
    assert!(
        steps
            .iter()
            .any(|s| s["path"] == "CLAUDE.md" && s["status"] == "written")
    );
    assert!(
        steps
            .iter()
            .any(|s| s["path"] == ".claude/settings.json" && s["step"] == "hooks")
    );
    assert_eq!(tree(&dir), before);
    let _ = fs::remove_dir_all(&dir);
}

/// A dry run names the command that applies its plan, first in
/// `next_actions`. After the install, a dry run plans no writes and names no
/// apply command.
#[test]
fn install_dry_run_names_the_apply_command() {
    let dir = agent_temp_dir("dry-run-apply");
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    let args = [
        "install",
        "--dry-run",
        "--harness",
        "codex",
        "--without",
        "mcp",
    ];

    let output = run_agent(&dir, &home, &args);
    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    let json = crate::common::parse_json(&output);
    let first = &json["next_actions"][0];
    assert_eq!(first["id"], "agent-install-apply", "json: {json}");
    assert_eq!(first["mutating"], true);
    let command = first["command"].as_str().unwrap();
    assert!(
        command.starts_with("fallow setup agent install --harness codex --without mcp --root "),
        "the command must repeat the plan flags and drop --dry-run: {command}"
    );
    assert!(!command.contains("--dry-run"), "{command}");

    let install = run_agent(
        &dir,
        &home,
        &["install", "--harness", "codex", "--without", "mcp"],
    );
    assert_eq!(install.code, 0, "stderr: {}", install.stderr);
    let again = crate::common::parse_json(&run_agent(&dir, &home, &args));
    let ids: Vec<&str> = again["next_actions"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|action| action["id"].as_str())
        .collect();
    assert!(
        !ids.contains(&"agent-install-apply"),
        "nothing is left to write, so no apply command: {ids:?}"
    );
    let _ = fs::remove_dir_all(&dir);
}

/// `--strict` writes strict mode into the gate script, and the apply command
/// of a dry run repeats it.
#[test]
fn install_strict_writes_strict_mode_into_the_gate() {
    let dir = agent_temp_dir("strict");
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    let args = [
        "install",
        "--harness",
        "codex",
        "--without",
        "mcp",
        "--strict",
    ];

    let dry = run_agent(&dir, &home, &[&args[..], &["--dry-run"]].concat());
    assert_eq!(dry.code, 0, "stderr: {}", dry.stderr);
    let json = crate::common::parse_json(&dry);
    let command = json["next_actions"][0]["command"].as_str().unwrap();
    assert!(
        command.starts_with("fallow setup agent install --harness codex --without mcp --strict "),
        "{command}"
    );

    let install = run_agent(&dir, &home, &args);
    assert_eq!(install.code, 0, "stderr: {}", install.stderr);
    let script = fs::read_to_string(dir.join(".codex/hooks/fallow-gate.sh")).unwrap();
    assert!(script.lines().any(|line| line == "GATE_STRICT='1'"));

    let refused = run_agent(&dir, &home, &["install", "--without", "hooks", "--strict"]);
    assert_eq!(refused.code, 2, "stdout: {}", refused.stdout);
    assert!(
        refused.stdout.contains("remove --without hooks"),
        "{}",
        refused.stdout
    );
    let _ = fs::remove_dir_all(&dir);
}

/// `--local-only` writes local-only mode into a project-scope gate script, is
/// repeated by the dry-run apply command, works alongside `--strict`, and is
/// rejected with `--without hooks` or `--user`.
#[test]
fn install_local_only_writes_local_only_mode_into_the_gate() {
    let dir = agent_temp_dir("local-only");
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    let args = [
        "install",
        "--harness",
        "codex",
        "--without",
        "mcp",
        "--strict",
        "--local-only",
    ];

    let dry = run_agent(&dir, &home, &[&args[..], &["--dry-run"]].concat());
    assert_eq!(dry.code, 0, "stderr: {}", dry.stderr);
    let json = crate::common::parse_json(&dry);
    let command = json["next_actions"][0]["command"].as_str().unwrap();
    assert!(
        command.starts_with(
            "fallow setup agent install --harness codex --without mcp --strict --local-only "
        ),
        "{command}"
    );

    let install = run_agent(&dir, &home, &args);
    assert_eq!(install.code, 0, "stderr: {}", install.stderr);
    let script = fs::read_to_string(dir.join(".codex/hooks/fallow-gate.sh")).unwrap();
    assert!(script.lines().any(|line| line == "GATE_STRICT='1'"));
    assert!(script.lines().any(|line| line == "GATE_LOCAL_ONLY='1'"));

    let status = crate::common::run_fallow_raw(&[
        "setup",
        "hooks",
        "status",
        "--root",
        dir.to_str().unwrap(),
        "--format",
        "json",
    ]);
    assert_eq!(status.code, 0, "stderr: {}", status.stderr);
    let status_json = crate::common::parse_json(&status);
    assert_eq!(status_json["hooks"]["codex_gate"]["installed"], true);
    assert_eq!(status_json["hooks"]["codex_gate"]["user_edited"], false);

    let refused_hooks = run_agent(
        &dir,
        &home,
        &["install", "--without", "hooks", "--local-only"],
    );
    assert_eq!(refused_hooks.code, 2, "stdout: {}", refused_hooks.stdout);
    assert!(
        refused_hooks.stdout.contains("remove --without hooks"),
        "{}",
        refused_hooks.stdout
    );

    let refused_user = run_agent(&dir, &home, &["install", "--user", "--local-only"]);
    assert_eq!(refused_user.code, 2, "stdout: {}", refused_user.stdout);
    assert!(
        refused_user.stdout.contains("remove --user"),
        "{}",
        refused_user.stdout
    );

    let refused_hooks_user = crate::common::run_fallow_raw(&[
        "setup",
        "hooks",
        "install",
        "--target",
        "agent",
        "--user",
        "--local-only",
        "--root",
        dir.to_str().unwrap(),
    ]);
    assert_eq!(
        refused_hooks_user.code, 2,
        "stderr: {}",
        refused_hooks_user.stderr
    );
    assert!(
        refused_hooks_user.stderr.contains("remove --user"),
        "{}",
        refused_hooks_user.stderr
    );

    let refused_hooks_git = crate::common::run_fallow_raw(&[
        "setup",
        "hooks",
        "install",
        "--target",
        "git",
        "--local-only",
        "--root",
        dir.to_str().unwrap(),
    ]);
    assert_eq!(
        refused_hooks_git.code, 2,
        "stderr: {}",
        refused_hooks_git.stderr
    );
    assert!(
        refused_hooks_git.stderr.contains("--local-only"),
        "{}",
        refused_hooks_git.stderr
    );

    let _ = fs::remove_dir_all(&dir);
}

/// A harness that only the session environment detects is repeated as
/// `--harness`. The person who runs the command in a plain shell must get the
/// same plan as the dry run.
#[test]
fn install_dry_run_apply_command_repeats_a_detected_harness() {
    let dir = agent_temp_dir("dry-run-apply-detected");
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    let root_str = dir.to_str().unwrap();
    let output = run_fallow_raw_with_env(
        &[
            "setup",
            "agent",
            "install",
            "--dry-run",
            "--root",
            root_str,
            "--format",
            "json",
        ],
        &[
            ("HOME", home.to_str().unwrap()),
            ("CLAUDECODE", "1"),
            ("CODEX_THREAD_ID", ""),
            ("CURSOR_AGENT", ""),
        ],
    );
    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    let json = crate::common::parse_json(&output);
    assert_eq!(json["detected"], true, "json: {json}");
    let first = &json["next_actions"][0];
    assert_eq!(first["id"], "agent-install-apply", "json: {json}");
    let command = first["command"].as_str().unwrap();
    assert!(
        command.starts_with("fallow setup agent install --harness claude --root "),
        "a detected harness must be explicit in the apply command: {command}"
    );
    let _ = fs::remove_dir_all(&dir);
}

/// `codex mcp add` writes a user-level entry. The printed command uses the
/// absolute `fallow-mcp` on `PATH` outside the project, never the npx
/// launcher or a launcher of the project.
#[test]
fn codex_mcp_add_uses_the_user_level_launcher() {
    let dir = agent_temp_dir("codex-mcp-add");
    let home = dir.join("home");
    let global = tempfile::tempdir().unwrap();
    for bin in [dir.join("node_modules/.bin"), global.path().to_path_buf()] {
        fs::create_dir_all(&bin).unwrap();
        fs::write(bin.join("fallow-mcp"), "#!/bin/sh\n").unwrap();
    }
    fs::create_dir_all(&home).unwrap();
    let path = std::env::join_paths(
        [dir.join("node_modules/.bin"), global.path().to_path_buf()]
            .into_iter()
            .chain(std::env::split_paths(
                &std::env::var_os("PATH").unwrap_or_default(),
            )),
    )
    .unwrap();
    let output = run_fallow_raw_with_env(
        &[
            "setup",
            "agent",
            "install",
            "--harness",
            "codex",
            "--dry-run",
            "--root",
            dir.to_str().unwrap(),
            "--format",
            "json",
        ],
        &[
            ("HOME", home.to_str().unwrap()),
            ("PATH", path.to_str().unwrap()),
            ("CLAUDECODE", ""),
            ("CODEX_THREAD_ID", ""),
            ("CURSOR_AGENT", ""),
        ],
    );
    let json = crate::common::parse_json(&output);
    let command = next_action_command(&json, "codex-mcp-add");
    assert_eq!(
        command,
        format!(
            "codex mcp add fallow -- {}",
            shell_quoted(&global.path().join("fallow-mcp"))
        )
    );
    let _ = fs::remove_dir_all(&dir);
}

fn status_json(dir: &Path, home: &Path) -> serde_json::Value {
    let output = run_fallow_raw_with_env(
        &[
            "setup",
            "agent",
            "status",
            "--root",
            dir.to_str().unwrap(),
            "--format",
            "json",
        ],
        &[
            ("HOME", home.to_str().unwrap()),
            ("CLAUDECODE", ""),
            ("CODEX_THREAD_ID", ""),
            ("CURSOR_AGENT", ""),
        ],
    );
    crate::common::parse_json(&output)
}

fn surface<'a>(json: &'a serde_json::Value, suffix: &str) -> &'a serde_json::Value {
    json["surfaces"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| {
            row["path"]
                .as_str()
                .is_some_and(|path| path.ends_with(suffix))
        })
        .unwrap_or_else(|| panic!("no {suffix} row: {json}"))
}

/// A user-level gate from an older fallow, or a user-level `npx` MCP entry,
/// runs a launcher of each project. Status reports both as stale and offers
/// the user-scope reinstall.
#[test]
fn status_reports_old_user_level_gates_and_npx_entries_as_stale() {
    let dir = agent_temp_dir("user-stale");
    let home = dir.join("home");
    fs::create_dir_all(home.join(".claude/hooks")).unwrap();
    fs::create_dir_all(home.join(".codex")).unwrap();
    fs::write(
        home.join(".claude/hooks/fallow-gate.sh"),
        "#!/usr/bin/env bash\n# Generated by fallow setup-hooks.\n",
    )
    .unwrap();
    fs::write(
        home.join(".codex/config.toml"),
        "[mcp_servers.fallow]\ncommand = \"npx\"\nargs = [\"--no\", \"fallow-mcp\"]\n",
    )
    .unwrap();
    fs::write(
        home.join(".claude.json"),
        r#"{"mcpServers":{"fallow":{"command":"npx","args":["--no","fallow-mcp"]}}}"#,
    )
    .unwrap();

    let json = status_json(&dir, &home);

    assert_eq!(
        surface(&json, "~/.claude/hooks/fallow-gate.sh")["state"],
        "stale",
        "{json}"
    );
    assert_eq!(
        surface(&json, "~/.codex/config.toml")["state"],
        "stale",
        "{json}"
    );
    assert_eq!(surface(&json, "~/.claude.json")["state"], "stale", "{json}");
    assert!(next_action_command(&json, "agent-install-user").contains("--user"));
    let _ = fs::remove_dir_all(&dir);
}

/// A project gate whose handler is not the one this fallow writes for the
/// root, for example the absolute root of another checkout, may not run.
/// Status must not report it as installed.
#[test]
fn status_reports_a_foreign_checkout_handler_as_stale() {
    let dir = agent_temp_dir("handler-stale");
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    let install = run_agent(
        &dir,
        &home,
        &["install", "--harness", "codex", "--without", "mcp"],
    );
    assert_eq!(install.code, 0, "stderr: {}", install.stderr);
    const HANDLER_NOTE: &str = "the hook handler is not the one";
    let before = status_json(&dir, &home);
    let detail = surface(&before, ".codex/hooks/fallow-gate.sh")["detail"].to_string();
    assert!(!detail.contains(HANDLER_NOTE), "{before}");

    let hooks = dir.join(".codex/hooks.json");
    let text = fs::read_to_string(&hooks).unwrap();
    let mut value: serde_json::Value = serde_json::from_str(&text).unwrap();
    value["hooks"]["PreToolUse"][0]["hooks"][0]["command"] = serde_json::Value::String(
        "r=\"$(cd '/elsewhere/app' 2>/dev/null && pwd -P)\" || exit 0; [ -f \"$r/.codex/hooks/fallow-gate.sh\" ] || exit 0; d=\"$(pwd -P)\"; until [ \"$d\" = \"$r\" ] || [ -e \"$d/.git\" ] || [ \"$d\" = / ]; do d=\"$(dirname \"$d\")\"; done; [ \"$d\" = \"$r\" ] || exit 0; cd \"$r\" && exec ./.codex/hooks/fallow-gate.sh".to_string(),
    );
    fs::write(&hooks, serde_json::to_string_pretty(&value).unwrap()).unwrap();

    let json = status_json(&dir, &home);
    let row = surface(&json, ".codex/hooks/fallow-gate.sh");
    assert_eq!(row["state"], "stale", "{json}");
    assert!(row["detail"].to_string().contains(HANDLER_NOTE), "{json}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn install_is_idempotent_and_uninstall_round_trips() {
    let dir = agent_temp_dir("round-trip");
    let home = dir.join("home");
    fs::create_dir_all(dir.join(".claude")).unwrap();
    fs::create_dir_all(dir.join(".codex")).unwrap();
    fs::create_dir_all(&home).unwrap();
    fs::write(
        dir.join(".mcp.json"),
        "{\n  \"mcpServers\": {\n    \"other\": {\n      \"command\": \"x\"\n    }\n  }\n}\n",
    )
    .unwrap();
    let before = tree(&dir);

    let first = run_agent(&dir, &home, &["install", "--approve"]);
    assert_eq!(first.code, 0, "stderr: {}", first.stderr);
    let json = crate::common::parse_json(&first);
    assert_eq!(json["harnesses"], serde_json::json!(["claude", "codex"]));
    let steps = json["steps"].as_array().unwrap();
    let written: Vec<&str> = steps
        .iter()
        .filter(|s| s["status"] == "written")
        .filter_map(|s| s["path"].as_str())
        .collect();
    for expected in [
        "AGENTS.md",
        "CLAUDE.md",
        ".agents/skills/fallow",
        ".agents/skills/fallow-setup",
        ".claude/skills/fallow",
        ".claude/skills/fallow-setup",
        ".mcp.json",
        ".claude/settings.local.json",
        ".codex/config.toml",
        ".claude/settings.json",
        ".claude/hooks/fallow-gate.sh",
        ".codex/hooks.json",
        ".codex/hooks/fallow-gate.sh",
    ] {
        assert!(
            written.contains(&expected),
            "{expected} missing from {written:?}"
        );
    }
    let mcp: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(dir.join(".mcp.json")).unwrap()).unwrap();
    assert_eq!(mcp["mcpServers"]["other"]["command"], "x");
    assert_eq!(mcp["mcpServers"]["fallow"]["type"], "stdio");
    let codex = fs::read_to_string(dir.join(".codex/config.toml")).unwrap();
    assert!(codex.contains("[mcp_servers.fallow]"));
    let after_first = tree(&dir);

    let second = run_agent(&dir, &home, &["install", "--approve"]);
    assert_eq!(second.code, 0, "stderr: {}", second.stderr);
    let json = crate::common::parse_json(&second);
    let statuses: Vec<&str> = json["steps"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|s| s["status"].as_str())
        .collect();
    assert!(
        statuses
            .iter()
            .all(|s| *s == "unchanged" || *s == "skipped"),
        "{statuses:?}"
    );
    assert_eq!(tree(&dir), after_first);

    let status = run_agent(&dir, &home, &["status"]);
    assert_eq!(status.code, 0, "stderr: {}", status.stderr);
    let json = crate::common::parse_json(&status);
    let surfaces = json["surfaces"].as_array().unwrap();
    for skill in [".claude/skills/fallow", ".claude/skills/fallow-setup"] {
        assert!(
            surfaces
                .iter()
                .any(|s| s["path"] == skill && s["state"] == "installed"),
            "{skill} missing from {surfaces:?}"
        );
    }
    assert!(
        surfaces
            .iter()
            .any(|s| s["path"] == ".mcp.json" && s["state"] == "installed")
    );

    let removed = run_agent(&dir, &home, &["uninstall"]);
    assert_eq!(removed.code, 0, "stderr: {}", removed.stderr);
    let mut after = tree(&dir);
    after.retain(|entry| !entry.starts_with(".claude/settings.json"));
    assert_eq!(after, before);
    let settings = fs::read_to_string(dir.join(".claude/settings.json")).unwrap();
    assert!(!settings.contains("fallow"), "{settings}");
    assert!(!dir.join(".claude/settings.local.json").exists());
    assert!(!dir.join(".codex/config.toml").exists());
    assert!(!dir.join(".codex/hooks.json").exists());
    assert!(!dir.join(".codex/hooks").exists());
    let _ = fs::remove_dir_all(&dir);
}

/// The `PATH` of the test process without each directory that holds a
/// `fallow-mcp` launcher, so the MCP step cannot find one on `PATH`.
fn path_without_fallow_mcp() -> std::ffi::OsString {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let kept: Vec<PathBuf> = std::env::split_paths(&path)
        .filter(|dir| {
            ["fallow-mcp", "fallow-mcp.exe", "fallow-mcp.cmd"]
                .iter()
                .all(|name| !dir.join(name).exists())
        })
        .collect();
    std::env::join_paths(kept).unwrap()
}

/// The plain CLI build has no `mcp-server` subcommand, although clap answers
/// `fallow mcp-server --version` with exit code 0. Without another launcher,
/// the MCP step must skip and must not name `fallow mcp-server`, which fails
/// with this binary.
#[test]
fn plain_cli_binary_is_not_an_mcp_launcher() {
    let dir = agent_temp_dir("plain-cli-mcp");
    fs::remove_file(dir.join("node_modules/.bin/fallow-mcp")).unwrap();
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    let path = path_without_fallow_mcp();

    let output = run_fallow_raw_with_env(
        &[
            "setup",
            "agent",
            "install",
            "--dry-run",
            "--harness",
            "codex",
            "--root",
            dir.to_str().unwrap(),
            "--format",
            "json",
        ],
        &[
            ("HOME", home.to_str().unwrap()),
            ("PATH", path.to_str().unwrap()),
            ("CLAUDECODE", ""),
            ("CODEX_THREAD_ID", ""),
            ("CURSOR_AGENT", ""),
        ],
    );
    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    assert!(
        !output.stdout.contains("mcp-server"),
        "the plain CLI cannot serve MCP: {}",
        output.stdout
    );
    let json = crate::common::parse_json(&output);
    let mcp = json["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["step"] == "mcp" && s["harness"] == "codex")
        .expect("codex MCP step");
    assert_eq!(mcp["status"], "skipped", "{mcp}");
    assert_eq!(mcp["reason"], "mcp_entry_unavailable", "{mcp}");
    let detail = mcp["detail"].as_str().unwrap();
    assert!(detail.contains("cargo install fallow-mcp"), "{detail}");
    let _ = fs::remove_dir_all(&dir);
}

fn write_stub_fallow_mcp(dir: &Path) {
    fs::create_dir_all(dir).unwrap();
    let name = if cfg!(windows) {
        "fallow-mcp.cmd"
    } else {
        "fallow-mcp"
    };
    let launcher = dir.join(name);
    fs::write(&launcher, "#!/bin/sh\necho fallow-mcp 0.0.0\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&launcher).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&launcher, perms).unwrap();
    }
}

#[test]
fn status_reports_an_mcp_entry_without_its_launcher_as_stale() {
    let dir = agent_temp_dir("mcp-launcher-missing");
    fs::remove_file(dir.join("node_modules/.bin/fallow-mcp")).unwrap();
    let home = dir.join("home");
    let stub_bin = dir.join("stub-bin");
    fs::create_dir_all(&home).unwrap();
    write_stub_fallow_mcp(&stub_bin);

    let base_path = path_without_fallow_mcp();
    let with_launcher_path =
        std::env::join_paths(std::iter::once(stub_bin).chain(std::env::split_paths(&base_path)))
            .unwrap();
    let root_str = dir.to_str().unwrap();
    let home_str = home.to_str().unwrap();

    let install = run_fallow_raw_with_env(
        &[
            "setup",
            "agent",
            "install",
            "--harness",
            "claude",
            "--without",
            "guide,skill,hooks",
            "--root",
            root_str,
            "--format",
            "json",
        ],
        &[
            ("HOME", home_str),
            ("PATH", with_launcher_path.to_str().unwrap()),
            ("CLAUDECODE", ""),
            ("CODEX_THREAD_ID", ""),
            ("CURSOR_AGENT", ""),
        ],
    );
    assert_eq!(install.code, 0, "stderr: {}", install.stderr);

    let status_args = [
        "setup", "agent", "status", "--root", root_str, "--format", "json",
    ];
    let ok_status = run_fallow_raw_with_env(
        &status_args,
        &[
            ("HOME", home_str),
            ("PATH", with_launcher_path.to_str().unwrap()),
        ],
    );
    assert_eq!(ok_status.code, 0, "stderr: {}", ok_status.stderr);
    let ok_json = crate::common::parse_json(&ok_status);
    let ok_row = ok_json["surfaces"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["step"] == "mcp" && row["path"] == ".mcp.json")
        .expect(".mcp.json row");
    assert_eq!(ok_row["state"], "installed", "{ok_row}");

    let missing_status = run_fallow_raw_with_env(
        &status_args,
        &[("HOME", home_str), ("PATH", base_path.to_str().unwrap())],
    );
    assert_eq!(missing_status.code, 0, "stderr: {}", missing_status.stderr);
    let missing_json = crate::common::parse_json(&missing_status);
    let stale_row = missing_json["surfaces"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["step"] == "mcp" && row["path"] == ".mcp.json")
        .expect(".mcp.json row");
    assert_eq!(stale_row["state"], "stale", "{stale_row}");
    let detail = stale_row["detail"].as_str().unwrap_or_default();
    assert!(detail.contains("not on PATH"), "{detail}");
    let missing_action = missing_json["next_actions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|action| action["id"] == "mcp-launcher-missing")
        .expect("mcp-launcher-missing next action");
    assert_eq!(missing_action["mutating"], false, "{missing_action}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn nothing_detected_writes_only_neutral_files() {
    let dir = agent_temp_dir("neutral");
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    let output = run_agent(&dir, &home, &["install"]);
    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    let json = crate::common::parse_json(&output);
    assert_eq!(json["harnesses"], serde_json::json!([]));
    assert!(dir.join("AGENTS.md").is_file());
    assert!(!dir.join("CLAUDE.md").exists());
    assert!(!dir.join(".claude").exists());
    assert!(!dir.join(".mcp.json").exists());
    assert!(
        json["next_actions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["id"] == "choose-harness")
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn grok_harness_has_one_cli_and_json_spelling() {
    let dir = agent_temp_dir("grok");
    let home = dir.join("home");
    for old in ["cursor", "grok-build"] {
        let output = run_agent(
            &dir,
            &home,
            &["install", &format!("--harness=claude,{old}")],
        );
        assert_eq!(output.code, 2);
        let report = crate::common::parse_json(&output);
        let hint = format!("Unknown harness '{old}'. Cursor is now Grok Build. Use 'grok'.");
        assert!(
            report["message"].as_str().unwrap().contains(&hint),
            "{report}"
        );
    }
    let legacy = crate::common::run_fallow_raw(&[
        "agent",
        "install",
        "--harness",
        "cursor",
        "--format",
        "json",
        "--root",
        dir.to_str().unwrap(),
    ]);
    assert_eq!(legacy.code, 2);
    let error = crate::common::parse_json(&legacy);
    assert!(
        error["message"]
            .as_str()
            .unwrap()
            .contains("fallow setup agent install --harness grok"),
        "{error}"
    );
    assert!(!dir.join("AGENTS.md").exists());
    fs::create_dir(dir.join(".grok")).unwrap();
    let output = run_agent(&dir, &home, &["install"]);
    assert_eq!(output.code, 0, "{}", output.stderr);
    let report = crate::common::parse_json(&output);
    assert_eq!(report["harnesses"], serde_json::json!(["grok"]));
    assert!(dir.join(".cursor/mcp.json").is_file());
    assert!(dir.join(".grok/skills/fallow/SKILL.md").is_file());
    let status = run_agent(&dir, &home, &["status"]);
    let report = crate::common::parse_json(&status);
    let rows = report["surfaces"].as_array().unwrap();
    assert!(
        rows.iter()
            .any(|row| row["harness"] == "grok" && row["state"] == "installed")
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn foreign_skill_is_refused_with_exit_two() {
    let dir = agent_temp_dir("foreign-skill");
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    let skill = dir.join(".agents/skills/fallow");
    fs::create_dir_all(&skill).unwrap();
    fs::write(skill.join("SKILL.md"), "---\nname: fallow\n---\nmine\n").unwrap();
    let output = run_agent(&dir, &home, &["install", "--harness", "grok"]);
    assert_eq!(output.code, 2, "stderr: {}", output.stderr);
    let json = crate::common::parse_json(&output);
    let refused = json["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["status"] == "refused")
        .unwrap();
    assert_eq!(refused["reason"], "skill_name_taken");
    assert_eq!(
        fs::read_to_string(skill.join("SKILL.md")).unwrap(),
        "---\nname: fallow\n---\nmine\n"
    );
    assert!(dir.join(".cursor/mcp.json").is_file());
    let _ = fs::remove_dir_all(&dir);
}

/// The gate runs the project-local `node_modules/.bin/fallow` before a
/// `fallow` on `PATH`. Status must then not ask the user to upgrade the
/// `PATH` fallow, because the gate does not run it.
#[cfg(unix)]
#[test]
fn status_reports_path_drift_only_when_the_gate_runs_the_path_fallow() {
    use std::os::unix::fs::PermissionsExt;

    let write_stub = |path: &Path| {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fallow_engine::stub_executable::write_stub_executable(
            path,
            "#!/bin/sh\necho 'fallow 0.0.1'\n",
        );
    };
    let dir = agent_temp_dir("path-drift");
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    let install = run_agent(&dir, &home, &["install", "--harness", "claude"]);
    assert_eq!(install.code, 0, "stderr: {}", install.stderr);
    // Status ignores a `PATH` fallow inside the project, so the global stub
    // lives in its own directory.
    let global = tempfile::tempdir().unwrap();
    let path_bin = global.path().to_path_buf();
    write_stub(&path_bin.join("fallow"));
    let path = std::env::join_paths(std::iter::once(path_bin).chain(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    )))
    .unwrap();
    let status = || {
        let output = run_fallow_raw_with_env(
            &[
                "setup",
                "agent",
                "status",
                "--root",
                dir.to_str().unwrap(),
                "--format",
                "json",
            ],
            &[
                ("HOME", home.to_str().unwrap()),
                ("PATH", path.to_str().unwrap()),
                ("CLAUDECODE", ""),
                ("CODEX_THREAD_ID", ""),
                ("CURSOR_AGENT", ""),
            ],
        );
        let json = crate::common::parse_json(&output);
        json["next_actions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|action| action["id"] == "gate-path-version")
    };

    write_stub(&dir.join("node_modules/.bin/fallow"));
    assert!(!status(), "the gate runs the project-local fallow");

    // The gate checks `-x`, so a launcher without the executable bit does not
    // run and the gate falls back to the fallow on PATH.
    fs::set_permissions(
        dir.join("node_modules/.bin/fallow"),
        fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    assert!(status(), "a launcher that is not executable does not run");

    fs::remove_file(dir.join("node_modules/.bin/fallow")).unwrap();
    assert!(status(), "the gate runs the fallow on PATH");
    let _ = fs::remove_dir_all(&dir);
}

fn shell_quoted(path: &Path) -> String {
    fallow_engine::shell_quote::shell_quote(path.to_str().unwrap())
}

fn next_action_command(json: &serde_json::Value, id: &str) -> String {
    json["next_actions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|action| action["id"] == id)
        .unwrap_or_else(|| panic!("no {id} action: {json}"))["command"]
        .as_str()
        .unwrap()
        .to_string()
}

/// A follow-up command runs from another shell, so it repeats the inspected
/// root and the excluded steps of the run.
#[test]
fn install_approve_command_keeps_the_root_and_the_excluded_steps() {
    let dir = agent_temp_dir("approve-scope");
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    let output = run_agent(
        &dir,
        &home,
        &[
            "install",
            "--harness",
            "claude",
            "--without",
            "hooks",
            "--force",
        ],
    );
    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    let json = crate::common::parse_json(&output);
    let root = shell_quoted(&dir);
    assert_eq!(
        next_action_command(&json, "claude-approve-mcp"),
        format!(
            "fallow setup agent install --harness claude --without hooks --approve --root {root}"
        ),
        "the approve command must not repeat --force"
    );
    assert_eq!(
        next_action_command(&json, "recommend-config"),
        format!("fallow setup recommend --format json --root {root}")
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn status_suggests_user_install_for_stale_and_foreign_home_skills() {
    for (label, skill_root, display_prefix) in [
        ("claude", ".claude/skills", "~/.claude/skills"),
        ("neutral", ".agents/skills", "~/.agents/skills"),
    ] {
        let dir = agent_temp_dir(&format!("status-user-skills-{label}"));
        let home = dir.join("home");
        let stale_skill = home.join(skill_root).join("fallow");
        let foreign_skill = home.join(skill_root).join("fallow-setup");
        fs::create_dir_all(&stale_skill).unwrap();
        fs::create_dir_all(&foreign_skill).unwrap();
        fs::write(
            stale_skill.join("SKILL.md"),
            "<!-- fallow:agent-install v1 skill=embedded version=0.0.1-old -->\n# Stale\n",
        )
        .unwrap();
        fs::write(foreign_skill.join("SKILL.md"), "# Custom skill\n").unwrap();

        let output = run_agent(&dir, &home, &["status"]);
        assert_eq!(output.code, 0, "stderr: {}", output.stderr);
        let json = crate::common::parse_json(&output);
        let root = shell_quoted(&dir);
        assert_eq!(
            next_action_command(&json, "agent-install-user"),
            format!("fallow setup agent install --user --dry-run --root {root}")
        );
        assert_eq!(
            next_action_command(&json, "agent-install-user-force"),
            format!("fallow setup agent install --user --force --root {root}")
        );

        let apply = run_agent(&dir, &home, &["install", "--user", "--force"]);
        assert_eq!(apply.code, 0, "stderr: {}", apply.stderr);

        let after = run_agent(&dir, &home, &["status"]);
        assert_eq!(after.code, 0, "stderr: {}", after.stderr);
        let after_json = crate::common::parse_json(&after);
        let surfaces = after_json["surfaces"].as_array().unwrap();
        for skill_name in ["fallow", "fallow-setup"] {
            let home_path = format!("{display_prefix}/{skill_name}");
            let row = surfaces
                .iter()
                .find(|row| row["path"] == home_path)
                .unwrap_or_else(|| panic!("missing home row {home_path}: {after_json}"));
            assert_eq!(row["state"], "installed", "row: {row}");
        }
        let ids: Vec<&str> = after_json["next_actions"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|a| a["id"].as_str())
            .collect();
        assert!(!ids.contains(&"agent-install-user"), "ids: {ids:?}");
        assert!(!ids.contains(&"agent-install-user-force"), "ids: {ids:?}");
        let _ = fs::remove_dir_all(&dir);
    }
}

fn git_at(dir: &Path, args: &[&str]) {
    fs::create_dir_all(dir).unwrap();
    let status = std::process::Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

fn commit_at(dir: &Path) {
    git_at(dir, &["add", "-A"]);
    git_at(
        dir,
        &[
            "-c",
            "user.name=test",
            "-c",
            "user.email=test@example.com",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "init",
        ],
    );
}

/// The Codex project handler runs no gate in a repository nested in another
/// work tree, such as a submodule. Install and status say so; a linked
/// worktree of the outer repository gets no warning.
#[test]
fn install_and_status_warn_for_a_codex_gate_in_a_nested_repository() {
    const WARNING: &str = "the Codex gate does not run in a repository nested in another work tree";
    let dir = agent_temp_dir("nested-codex");
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    let inner = dir.join("inner");
    git_at(&inner, &["init", "-q"]);
    commit_at(&inner);
    let outer = dir.join("outer");
    git_at(&outer, &["init", "-q"]);
    commit_at(&outer);
    git_at(
        &outer,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            inner.to_str().unwrap(),
            "lib",
        ],
    );
    let linked = outer.join(".worktrees/feat");
    git_at(
        &outer,
        &[
            "worktree",
            "add",
            "-q",
            "--detach",
            linked.to_str().unwrap(),
        ],
    );

    let install = run_agent(
        &outer.join("lib"),
        &home,
        &["install", "--harness", "codex"],
    );
    assert!(install.stderr.contains(WARNING), "{}", install.stderr);
    let status = run_fallow_raw_with_env(
        &[
            "setup",
            "agent",
            "status",
            "--root",
            outer.join("lib").to_str().unwrap(),
        ],
        &[("HOME", home.to_str().unwrap())],
    );
    assert!(status.stderr.contains(WARNING), "{}", status.stderr);
    let linked_install = run_agent(&linked, &home, &["install", "--harness", "codex"]);
    assert!(
        !linked_install.stderr.contains(WARNING),
        "{}",
        linked_install.stderr
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn opencode_gemini_and_copilot_install_status_and_selective_uninstall() {
    let dir = agent_temp_dir("multi-harness");
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir(dir.join(".opencode")).unwrap();
    fs::create_dir(dir.join(".gemini")).unwrap();
    fs::create_dir_all(dir.join(".github")).unwrap();
    fs::write(dir.join(".github/copilot-instructions.md"), "# Copilot\n").unwrap();

    let install = run_agent(&dir, &home, &["install"]);
    assert_eq!(install.code, 0, "{}", install.stderr);
    let json = crate::common::parse_json(&install);
    assert_eq!(json["protocol_version"], 1);
    assert_eq!(json["schema_version"], 1);
    assert_eq!(
        json["harnesses"],
        serde_json::json!(["opencode", "gemini", "copilot"])
    );
    assert!(dir.join("opencode.json").is_file());
    assert!(dir.join(".gemini/settings.json").is_file());
    assert!(dir.join(".mcp.json").is_file());
    assert!(dir.join("GEMINI.md").is_file());
    assert!(dir.join(".agents/skills/fallow/SKILL.md").is_file());

    // Copilot `.mcp.json` must not fabricate Claude detection on subsequent status.
    let status = run_agent(&dir, &home, &["status"]);
    assert_eq!(status.code, 0, "{}", status.stderr);
    let status_json = crate::common::parse_json(&status);
    assert_eq!(status_json["protocol_version"], 1);
    assert_eq!(status_json["schema_version"], 1);
    let detected: Vec<&str> = status_json["evidence"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["harness"].as_str())
        .collect();
    assert_eq!(detected, vec!["opencode", "gemini", "copilot"]);

    // Selective uninstall of opencode removes opencode.json while keeping shared AGENTS.md & skills.
    let partial = run_agent(&dir, &home, &["uninstall", "--harness", "opencode"]);
    assert_eq!(partial.code, 0, "{}", partial.stderr);
    assert!(!dir.join("opencode.json").exists());
    assert!(dir.join("AGENTS.md").is_file());
    assert!(dir.join(".agents/skills/fallow/SKILL.md").is_file());
    assert!(dir.join(".gemini/settings.json").is_file());
    assert!(dir.join(".mcp.json").is_file());

    // Full uninstall removes remaining managed files cleanly.
    let full = run_agent(&dir, &home, &["uninstall"]);
    assert_eq!(full.code, 0, "{}", full.stderr);
    assert!(!dir.join("GEMINI.md").exists());
    assert!(!dir.join(".gemini/settings.json").exists());
    assert!(!dir.join(".mcp.json").exists());
    assert!(!dir.join(".agents/skills/fallow").exists());
    assert!(!dir.join("AGENTS.md").exists());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn explicit_copilot_install_in_empty_repo_does_not_detect_claude() {
    let dir = agent_temp_dir("copilot-empty");
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();

    let install = run_agent(&dir, &home, &["install", "--harness", "copilot"]);
    assert_eq!(install.code, 0, "{}", install.stderr);
    assert!(dir.join(".mcp.json").is_file());

    let status = run_agent(&dir, &home, &["status"]);
    assert_eq!(status.code, 0, "{}", status.stderr);
    let status_json = crate::common::parse_json(&status);
    assert_eq!(status_json["evidence"], serde_json::json!([]));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn selective_project_uninstall_ignores_home_harness_and_shared_mcp_checks_sibling_skills() {
    let dir = agent_temp_dir("selective-scope");
    let home = dir.join("home");
    // Unrelated home harness must not block project uninstall of Codex.
    fs::create_dir_all(home.join(".gemini")).unwrap();
    fs::create_dir_all(dir.join(".codex")).unwrap();

    let install = run_agent(&dir, &home, &["install", "--harness", "codex"]);
    assert_eq!(install.code, 0, "{}", install.stderr);
    let uninstall = run_agent(&dir, &home, &["uninstall", "--harness", "codex"]);
    assert_eq!(uninstall.code, 0, "{}", uninstall.stderr);
    assert!(!dir.join("AGENTS.md").exists());
    assert!(!dir.join(".agents/skills/fallow").exists());

    // When Claude has `.claude/` without disk skills, installing Copilot must
    // not turn FALLOW_MCP_SKILLS=off on the shared `.mcp.json`.
    fs::create_dir_all(dir.join(".claude")).unwrap();
    let claude_no_skill = run_agent(
        &dir,
        &home,
        &[
            "install",
            "--harness",
            "claude",
            "--without",
            "skill",
            "--without",
            "hooks",
        ],
    );
    assert_eq!(claude_no_skill.code, 0, "{}", claude_no_skill.stderr);
    let copilot_after = run_agent(&dir, &home, &["install", "--harness", "copilot"]);
    assert_eq!(copilot_after.code, 0, "{}", copilot_after.stderr);
    let mcp: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(dir.join(".mcp.json")).unwrap()).unwrap();
    assert!(
        mcp["mcpServers"]["fallow"].get("env").is_none(),
        "shared .mcp.json must keep MCP skills enabled while Claude lacks disk skills: {mcp}"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn opencode_jsonc_with_managed_entry_reports_installed_and_install_is_unchanged() {
    let dir = agent_temp_dir("opencode-jsonc");
    let home = dir.join("home");
    fs::create_dir_all(&home).unwrap();
    fs::write(
        dir.join("opencode.jsonc"),
        "// Project config\n{\n  \"mcp\": {\n    \"servers\": {\n      \"fallow\": {\n        \"type\": \"local\",\n        \"command\": [\"npx\", \"--no\", \"fallow-mcp\"],\n      },\n    },\n  },\n}\n",
    )
    .unwrap();

    let status = run_agent(&dir, &home, &["status"]);
    assert_eq!(status.code, 0, "{}", status.stderr);
    let status_json = crate::common::parse_json(&status);
    let oc_row = status_json["surfaces"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["harness"] == "opencode" && row["step"] == "mcp")
        .unwrap();
    assert_eq!(oc_row["state"], "installed", "{oc_row}");

    let install = run_agent(&dir, &home, &["install", "--harness", "opencode"]);
    assert_eq!(install.code, 0, "{}", install.stderr);
    let install_json = crate::common::parse_json(&install);
    let oc_step = install_json["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|step| step["harness"] == "opencode" && step["step"] == "mcp")
        .unwrap();
    assert_eq!(oc_step["status"], "unchanged", "{oc_step}");

    let _ = fs::remove_dir_all(&dir);
}
