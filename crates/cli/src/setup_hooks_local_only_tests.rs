//! Bash execution tests for `--local-only`, `FALLOW_GATE_LOCAL_ONLY`, and
//! Yarn Plug'n'Play vs `PATH` precedence in `fallow-gate.sh`.

use super::*;

/// Issue #7580: a project-scope gate with `--local-only` (with or without
/// `--strict`) blocks with exit 2 and an install hint when
/// `node_modules/.bin/fallow` is missing, and never runs a `fallow` or `npx`
/// on `PATH` (for input reading, JSON report reading, version probing, or
/// auditing).
#[test]
fn gate_local_only_blocks_missing_local_launcher_and_never_runs_path_fallow() {
    let tmp = tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let project = base.join("project");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(project.join("package.json"), "{}\n").unwrap();
    let log = base.join("path-calls.log");
    let bin = base.join("bin");
    write_stale_fallow(
        &bin.join("fallow"),
        &format!(
            "#!/bin/sh\necho \"path-fallow $*\" >> '{}'\ncase \"$1\" in\n  hooks) echo fallow-gate-json-v1 ;;\n  --version) echo 'fallow 4.0.1' ;;\n  audit) printf '{{\"verdict\":\"pass\"}}\\n' ;;\n  *) exit 1 ;;\nesac\n",
            log.display()
        ),
    );
    write_stale_fallow(
        &bin.join("npx"),
        &format!(
            "#!/bin/sh\necho \"path-npx $*\" >> '{}'\nif [ \"$1 $2 $3\" = '--no-install fallow --version' ]; then echo 'fallow 4.0.1'; exit 0; fi\nexit 1\n",
            log.display()
        ),
    );
    link_host_jq(&bin);
    let path_with_jq = format!("{}:/usr/bin:/bin", bin.display());
    let script_path = project.join(".claude/hooks/fallow-gate.sh");
    let input = br#"{"tool_input":{"command":"git commit -m x"}}"#;

    for strict in [false, true] {
        let _ = std::fs::remove_file(&log);
        let output = probe_gate_with_path(
            &render_local_only_gate_script(strict, true),
            &script_path,
            &project,
            &path_with_jq,
            input,
            &[],
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(2), "strict={strict}: {stderr}");
        assert!(
            stderr.contains("the project's fallow is not installed at")
                && stderr.contains("node_modules/.bin/fallow")
                && stderr.contains("package manager"),
            "strict={strict}: {stderr}"
        );
        assert!(
            calls(&log).is_empty(),
            "PATH fallow or npx must not run in local-only mode (strict={strict}): {}",
            calls(&log)
        );
    }

    // Without jq on PATH, local-only mode must still block (exit 2) rather
    // than skipping as "no native JSON reader or jq found".
    let sys_no_jq = system_bin_without_jq(&base);
    let path_without_jq = format!("{}:{}", bin.display(), sys_no_jq.display());
    let _ = std::fs::remove_file(&log);
    let no_jq = probe_gate_with_path(
        &render_local_only_gate_script(false, true),
        &script_path,
        &project,
        &path_without_jq,
        input,
        &[],
    );
    let no_jq_stderr = String::from_utf8_lossy(&no_jq.stderr);
    assert_eq!(no_jq.status.code(), Some(2), "{no_jq_stderr}");
    assert!(
        no_jq_stderr.contains("the project's fallow is not installed at"),
        "{no_jq_stderr}"
    );
    assert!(calls(&log).is_empty(), "{}", calls(&log));

    // A large hook input (> 8192 bytes) uses jq as GATE_INPUT_READER and still
    // never runs PATH fallow.
    if host_jq().is_some() {
        let _ = std::fs::remove_file(&log);
        let padding = "x".repeat(9000);
        let large_input = serde_json::json!({
            "tool_input": { "command": format!("git commit -m {padding}") }
        })
        .to_string();
        let large = probe_gate_with_path(
            &render_local_only_gate_script(false, true),
            &script_path,
            &project,
            &path_with_jq,
            large_input.as_bytes(),
            &[],
        );
        let large_stderr = String::from_utf8_lossy(&large.stderr);
        assert_eq!(large.status.code(), Some(2), "{large_stderr}");
        assert!(
            large_stderr.contains("the project's fallow is not installed at"),
            "{large_stderr}"
        );
        assert!(calls(&log).is_empty(), "{}", calls(&log));
    }
}

/// `FALLOW_GATE_LOCAL_ONLY` overrides the script setting: `1` enables
/// local-only mode on a default project gate, and `0` allows falling back to
/// `PATH` on a `--local-only` gate.
#[test]
fn gate_local_only_env_var_overrides_script_setting() {
    let tmp = tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let project = base.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let log = base.join("path-calls.log");
    let bin = base.join("bin");
    write_stale_fallow(
        &bin.join("fallow"),
        &format!(
            "#!/bin/sh\necho \"path-fallow $*\" >> '{}'\ncase \"$1\" in\n  hooks) echo fallow-gate-json-v1 ;;\n  --version) echo 'fallow 4.0.1' ;;\n  audit) printf '{{\"verdict\":\"pass\"}}\\n' ;;\n  *) exit 1 ;;\nesac\n",
            log.display()
        ),
    );
    link_host_jq(&bin);
    let path_with_jq = format!("{}:/usr/bin:/bin", bin.display());
    let script_path = project.join(".claude/hooks/fallow-gate.sh");
    let input = br#"{"tool_input":{"command":"git commit -m x"}}"#;

    let env_on = probe_gate_with_path(
        &rendered_gate_script(),
        &script_path,
        &project,
        &path_with_jq,
        input,
        &[("FALLOW_GATE_LOCAL_ONLY", Path::new("1"))],
    );
    let env_on_stderr = String::from_utf8_lossy(&env_on.stderr);
    assert_eq!(env_on.status.code(), Some(2), "{env_on_stderr}");
    assert!(
        env_on_stderr.contains("(FALLOW_GATE_LOCAL_ONLY is set)"),
        "{env_on_stderr}"
    );
    assert!(calls(&log).is_empty(), "{}", calls(&log));

    let _ = std::fs::remove_file(&log);
    let env_off = probe_gate_with_path(
        &render_local_only_gate_script(false, true),
        &script_path,
        &project,
        &path_with_jq,
        input,
        &[
            ("FALLOW_GATE_LOCAL_ONLY", Path::new("0")),
            ("FALLOW_GATE_MIN_VERSION", Path::new("")),
        ],
    );
    let env_off_stderr = String::from_utf8_lossy(&env_off.stderr);
    assert_eq!(env_off.status.code(), Some(0), "{env_off_stderr}");
    assert!(
        calls(&log).contains("path-fallow audit"),
        "expected PATH fallback when FALLOW_GATE_LOCAL_ONLY=0: {}",
        calls(&log)
    );
}

/// When `node_modules/.bin/fallow` exists but fails the `--version` probe,
/// `--local-only` blocks with exit 2 and never falls back to a working `fallow`
/// on `PATH`.
#[test]
fn gate_local_only_blocks_broken_local_launcher_and_never_runs_path_fallow() {
    let tmp = tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let project = base.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let log = base.join("path-calls.log");
    let bin = base.join("bin");
    write_stale_fallow(
        &project.join("node_modules/.bin/fallow"),
        "#!/bin/sh\necho \"Error: Cannot find module '@fallow-cli/linux-x64-gnu'\" >&2\nexit 1\n",
    );
    write_stale_fallow(
        &bin.join("fallow"),
        &format!(
            "#!/bin/sh\necho \"path-fallow $*\" >> '{}'\ncase \"$1\" in\n  --version) echo 'fallow 4.0.1' ;;\n  audit) printf '{{\"verdict\":\"pass\"}}\\n' ;;\n  *) exit 1 ;;\nesac\n",
            log.display()
        ),
    );
    link_host_jq(&bin);
    let path = format!("{}:/usr/bin:/bin", bin.display());
    let output = probe_gate_with_path(
        &render_local_only_gate_script(false, true),
        &project.join(".claude/hooks/fallow-gate.sh"),
        &project,
        &path,
        br#"{"tool_input":{"command":"git commit -m x"}}"#,
        &[],
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "{stderr}");
    assert!(
        stderr.contains("cannot print its fallow version")
            && stderr.contains("@fallow-cli/linux-x64-gnu"),
        "{stderr}"
    );
    assert!(calls(&log).is_empty(), "{}", calls(&log));
}

/// A working local launcher succeeds under `--local-only` and never touches a
/// `fallow` on `PATH`.
#[test]
fn gate_local_only_runs_working_local_launcher_and_never_runs_path_fallow() {
    let tmp = tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let project = base.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let local_log = base.join("local-calls.log");
    let path_log = base.join("path-calls.log");
    let bin = base.join("bin");
    write_stale_fallow(
        &project.join("node_modules/.bin/fallow"),
        &format!(
            "#!/bin/sh\necho \"local $*\" >> '{}'\ncase \"$1\" in\n  --version) echo 'fallow 4.0.1' ;;\n  audit) printf '{{\"verdict\":\"pass\"}}\\n' ;;\n  *) exit 1 ;;\nesac\n",
            local_log.display()
        ),
    );
    write_stale_fallow(
        &bin.join("fallow"),
        &format!(
            "#!/bin/sh\necho \"path $*\" >> '{}'\necho 'fallow 4.0.1'\n",
            path_log.display()
        ),
    );
    link_host_jq(&bin);
    let path = format!("{}:/usr/bin:/bin", bin.display());
    let output = probe_gate_with_path(
        &render_local_only_gate_script(true, true),
        &project.join(".claude/hooks/fallow-gate.sh"),
        &project,
        &path,
        br#"{"tool_input":{"command":"git commit -m x"}}"#,
        &[("FALLOW_GATE_MIN_VERSION", Path::new(""))],
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{stderr}");
    assert!(
        calls(&local_log).contains("local audit"),
        "{}",
        calls(&local_log)
    );
    assert!(calls(&path_log).is_empty(), "{}", calls(&path_log));
}

/// Yarn Plug'n'Play projects have no `node_modules/.bin`, so `yarn exec` must
/// run before `PATH` fallback when a `.pnp.*` manifest exists (at the install
/// root or in a workspace ancestor up to the git root), both with and without
/// `--local-only`.
#[test]
fn gate_prefers_yarn_plug_n_play_over_path_fallow() {
    let tmp = tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let repo = base.join("repo");
    let workspace = repo.join("packages/app");
    std::fs::create_dir_all(&workspace).unwrap();
    git_init(&repo);
    std::fs::write(repo.join(".pnp.cjs"), "module.exports = {};\n").unwrap();
    std::fs::write(repo.join("package.json"), "{}\n").unwrap();
    std::fs::write(workspace.join("package.json"), "{}\n").unwrap();
    let yarn_log = base.join("yarn-calls.log");
    let path_log = base.join("path-calls.log");
    let bin = base.join("bin");
    write_stale_fallow(
        &bin.join("yarn"),
        &format!(
            "#!/bin/sh\necho \"yarn $*\" >> '{}'\ncase \"$1 $2\" in\n  'bin fallow') echo \"$PWD/.yarn/fallow\"; exit 0 ;;\nesac\nif [ \"$1\" = exec ]; then\n  shift 3\n  case \"$1 $2 $3\" in\n    'hooks gate-runtime probe') echo fallow-gate-json-v1; exit 0 ;;\n    'hooks gate-runtime report') printf 'pass\\0\\0\\0'; exit 0 ;;\n  esac\n  case \"$1\" in\n    --version) echo 'fallow 4.0.1'; exit 0 ;;\n    audit) printf '{{\"verdict\":\"pass\"}}\\n'; exit 0 ;;\n  esac\nfi\nexit 1\n",
            yarn_log.display()
        ),
    );
    write_stale_fallow(
        &bin.join("fallow"),
        &format!(
            "#!/bin/sh\necho \"path $*\" >> '{}'\ncase \"$1\" in\n  --version) echo 'fallow 4.0.1' ;;\n  audit) printf '{{\"verdict\":\"pass\"}}\\n' ;;\n  *) exit 1 ;;\nesac\n",
            path_log.display()
        ),
    );
    link_host_jq(&bin);
    let path = format!("{}:/usr/bin:/bin", bin.display());

    for (label, target) in [("root", &repo), ("workspace", &workspace)] {
        for local_only in [false, true] {
            let _ = std::fs::remove_file(&yarn_log);
            let _ = std::fs::remove_file(&path_log);
            let output = probe_gate_with_path(
                &render_local_only_gate_script(false, local_only),
                &target.join(".claude/hooks/fallow-gate.sh"),
                target,
                &path,
                br#"{"tool_input":{"command":"git commit -m x"}}"#,
                &[("FALLOW_GATE_MIN_VERSION", Path::new(""))],
            );
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert_eq!(
                output.status.code(),
                Some(0),
                "{label} local_only={local_only}: {stderr}"
            );
            assert!(
                calls(&yarn_log).contains("yarn exec fallow -- audit"),
                "{label} local_only={local_only}: {}",
                calls(&yarn_log)
            );
            assert!(
                calls(&path_log).is_empty(),
                "PATH fallow must not run when Yarn PnP resolves fallow ({label} local_only={local_only}): {}",
                calls(&path_log)
            );
        }
    }
}

/// In a non-PnP repository (no `.pnp.*` manifest), default mode must not
/// invoke `yarn` before `PATH` when a working `fallow` is on `PATH`. Invoking
/// `yarn` eagerly can trigger corepack auto-pinning (`packageManager` edits)
/// or network stalls in npm/pnpm projects.
#[test]
fn gate_default_mode_does_not_invoke_yarn_in_non_pnp_repo_when_path_fallow_works() {
    let tmp = tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let project = base.join("project");
    std::fs::create_dir_all(&project).unwrap();
    git_init(&project);
    std::fs::write(project.join("package.json"), "{}\n").unwrap();
    let yarn_log = base.join("yarn-calls.log");
    let path_log = base.join("path-calls.log");
    let bin = base.join("bin");
    write_stale_fallow(
        &bin.join("yarn"),
        &format!(
            "#!/bin/sh\necho \"yarn $*\" >> '{}'\nexit 1\n",
            yarn_log.display()
        ),
    );
    write_stale_fallow(
        &bin.join("fallow"),
        &format!(
            "#!/bin/sh\necho \"path $*\" >> '{}'\ncase \"$1 $2 $3\" in\n  'hooks gate-runtime probe') echo fallow-gate-json-v1; exit 0 ;;\n  'hooks gate-runtime report') printf 'pass\\0\\0\\0'; exit 0 ;;\nesac\ncase \"$1\" in\n  --version) echo 'fallow 4.0.1' ;;\n  audit) printf '{{\"verdict\":\"pass\"}}\\n' ;;\n  *) exit 1 ;;\nesac\n",
            path_log.display()
        ),
    );
    link_host_jq(&bin);
    let path = format!("{}:/usr/bin:/bin", bin.display());
    let output = probe_gate_with_path(
        &rendered_gate_script(),
        &project.join(".claude/hooks/fallow-gate.sh"),
        &project,
        &path,
        br#"{"tool_input":{"command":"git commit -m x"}}"#,
        &[("FALLOW_GATE_MIN_VERSION", Path::new(""))],
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{stderr}");
    assert!(
        calls(&path_log).contains("path audit"),
        "{}",
        calls(&path_log)
    );
    assert!(
        calls(&yarn_log).is_empty(),
        "yarn must not be invoked before PATH in a non-PnP repo: {}",
        calls(&yarn_log)
    );
}
