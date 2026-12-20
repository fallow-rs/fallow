//! Exercise both permission protocols with the same audit results.

use super::{
    STUB_ERROR_MARKER, STUB_FAIL_MARKER, STUB_REPORT_FILE, commit_payload, init_repo, run_gate,
    run_gate_with_env, skip_without_tools, spaced_root, tempdir,
};

#[test]
fn grok_hooks_return_permissions_for_shell_commands() {
    if skip_without_tools() {
        return;
    }
    let (_tmp, root) = spaced_root();
    init_repo(&root);
    let home = tempdir().unwrap();
    let mut opts = crate::setup_hooks::tests::opts(&root);
    opts.agent = Some(crate::setup_hooks::HookAgentArg::Grok);
    crate::setup_hooks::execute_agent_hooks(&opts, crate::setup_hooks::Mode::Install).unwrap();
    let script = root.join(".cursor/hooks/fallow-gate.sh");
    let check = |command: &str, env: &[(&str, &str)], permission: &str| {
        let run = run_gate_with_env(
            &script,
            &root,
            home.path(),
            &serde_json::json!({"cwd":root,"command":command}),
            env,
        );
        assert!(run.output.status.success(), "{:?}", run.output);
        let reply: serde_json::Value = serde_json::from_slice(&run.output.stdout).unwrap();
        assert_eq!(reply["permission"], permission, "{:?}", run.output);
        if permission == "deny" {
            assert!(
                reply["agent_message"]
                    .as_str()
                    .unwrap()
                    .contains("unused.ts"),
                "{reply}"
            );
            assert!(!reply["agent_message"].as_str().unwrap().contains("old.ts"));
            assert!(reply["user_message"].is_string());
        }
        run.audit_dirs
    };
    for cmd in ["git commit", "git push"] {
        assert_eq!(check(cmd, &[], "allow"), std::slice::from_ref(&root));
    }
    // A v1 reader can decode PreToolUse but lack the shell-input operation.
    // The large event forces the external reader path.
    let old = root.join("node_modules/.bin/fallow");
    std::fs::create_dir_all(old.parent().unwrap()).unwrap();
    fallow_engine::stub_executable::write_stub_executable(
        &old,
        r#"#!/bin/sh
case "$1" in
  hooks)
    case "$3" in
      probe) echo fallow-gate-json-v1 ;;
      report) touch .read-report; printf 'fail\000false\000\000' ;;
      findings) echo 'unused-export unused.ts' ;;
      *) exit 2 ;;
    esac ;;
  --version) echo 'fallow 9.0.0' ;;
  audit) cat .stub-report; exit 1 ;;
esac
"#,
    );
    let report = root.join(STUB_REPORT_FILE);
    let failing = serde_json::json!({
        "verdict":"fail",
        "dead_code":{"findings":[
            {"rule":"unused-export","details":{"introduced":true,"path":"unused.ts","export_name":"unused"},"actions":[]},
            {"rule":"unused-export","details":{"introduced":false,"path":"old.ts"},"actions":[]}
        ]}
    });
    std::fs::write(&report, failing.to_string()).unwrap();
    check(&format!("git push # {}", "x".repeat(9000)), &[], "deny");
    assert!(root.join(".read-report").exists());
    std::fs::remove_file(old).unwrap();
    for cmd in ["git commit", "git push", "git -c a.b=c push"] {
        check(cmd, &[], "deny");
    }
    for cmd in ["echo hello", "git log commit-message.txt", "git stash push"] {
        assert!(check(cmd, &[], "allow").is_empty());
    }
    check("git push", &[("FALLOW_STUB_STATUS", "2")], "deny");
    std::fs::write(&report, "{").unwrap();
    for status in ["2", "124"] {
        check("git push", &[("FALLOW_STUB_STATUS", status)], "allow");
    }
    check("git push", &[("PATH", "/usr/bin:/bin")], "allow");
    let strict = run_gate_with_env(
        &script,
        &root,
        home.path(),
        &serde_json::json!({"cwd":root,"command":"git push"}),
        &[("PATH", "/usr/bin:/bin"), ("FALLOW_GATE_STRICT", "1")],
    );
    let reply: serde_json::Value = serde_json::from_slice(&strict.output.stdout).unwrap();
    assert_eq!(reply["permission"], "deny");
    assert!(
        reply["agent_message"]
            .as_str()
            .unwrap()
            .contains("binary not found"),
        "{reply}"
    );
    std::fs::write(&report, "bad JSON").unwrap();
    check("git push", &[], "allow");
    std::fs::write(root.join(STUB_ERROR_MARKER), "").unwrap();
    check("git commit", &[], "allow");
}

#[test]
fn grok_hooks_and_claude_agree_in_one_project() {
    if skip_without_tools() {
        return;
    }
    let (_tmp, root) = spaced_root();
    init_repo(&root);
    for dir in [".grok", ".claude"] {
        std::fs::create_dir(root.join(dir)).unwrap();
    }
    crate::setup_hooks::execute_agent_hooks(
        &crate::setup_hooks::tests::opts(&root),
        crate::setup_hooks::Mode::Install,
    )
    .unwrap();
    let status = serde_json::to_value(crate::setup_hooks::build_hooks_status(&root)).unwrap();
    for agent in ["claude", "grok"] {
        assert_eq!(status[agent]["installed"], true);
    }
    let home = tempdir().unwrap();
    for fail in [false, true] {
        if fail {
            std::fs::write(root.join(STUB_FAIL_MARKER), "").unwrap();
        }
        let claude = run_gate(
            &root.join(".claude/hooks/fallow-gate.sh"),
            &root,
            home.path(),
            &commit_payload(&root),
        );
        assert_eq!(claude.output.status.code(), Some(if fail { 2 } else { 0 }));
        let grok = run_gate(
            &root.join(".cursor/hooks/fallow-gate.sh"),
            &root,
            home.path(),
            &serde_json::json!({"cwd":root,"command":"git commit -m test"}),
        );
        let reply: serde_json::Value = serde_json::from_slice(&grok.output.stdout).unwrap();
        assert_eq!(reply["permission"], if fail { "deny" } else { "allow" });
    }
}

#[test]
fn grok_hooks_replace_invalid_json_only_on_forced_install() {
    use crate::setup_hooks::{
        HookAgentArg, Mode, SetupHooksFlags, execute_agent_hooks, tests::opts,
    };
    let root = tempdir().unwrap();
    let mut options = opts(root.path());
    options.agent = Some(HookAgentArg::Grok);
    let path = root.path().join(".cursor/hooks.json");
    std::fs::create_dir(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "{").unwrap();
    assert!(execute_agent_hooks(&options, Mode::Install).is_err());
    options.flags = options.flags.with(SetupHooksFlags::FORCE);
    assert!(execute_agent_hooks(&options, Mode::Uninstall).is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "{");
    execute_agent_hooks(&options, Mode::Install).unwrap();
    assert!(crate::setup_hooks::grok_status(root.path(), false).installed);
}

#[test]
fn installs_do_not_register_foreign_scripts() {
    use crate::setup_hooks::{HookAgentArg, Mode, execute_agent_hooks, tests::opts};
    for (agent, dir, config) in [
        (HookAgentArg::Claude, ".claude", "settings.json"),
        (HookAgentArg::Codex, ".codex", "hooks.json"),
        (HookAgentArg::Grok, ".cursor", "hooks.json"),
    ] {
        let root = tempdir().unwrap();
        let base = root.path().join(dir);
        std::fs::create_dir_all(base.join("hooks")).unwrap();
        let script = base.join("hooks/fallow-gate.sh");
        std::fs::write(&script, "other").unwrap();
        let mut options = opts(root.path());
        options.agent = Some(agent);
        assert!(execute_agent_hooks(&options, Mode::Install).is_err());
        assert!(!base.join(config).exists());
        assert_eq!(std::fs::read_to_string(script).unwrap(), "other");
    }
}

#[test]
fn invalid_grok_config_leaves_other_gates_untouched() {
    use crate::setup_hooks::{Mode, execute_agent_hooks, tests::opts};
    let root = tempdir().unwrap();
    let options = opts(root.path());
    let claude = root.path().join(".claude");
    let grok = root.path().join(".cursor");
    std::fs::create_dir(&claude).unwrap();
    std::fs::create_dir(&grok).unwrap();
    let path = grok.join("hooks.json");
    std::fs::write(&path, "{").unwrap();
    assert!(execute_agent_hooks(&options, Mode::Install).is_err());
    assert!(!claude.join("settings.json").exists());
    std::fs::remove_file(&path).unwrap();
    execute_agent_hooks(&options, Mode::Install).unwrap();
    std::fs::write(path, "{").unwrap();
    assert!(execute_agent_hooks(&options, Mode::Uninstall).is_err());
    assert!(claude.join("hooks/fallow-gate.sh").exists());
}
