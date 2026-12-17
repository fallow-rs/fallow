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
    let report = root.join(STUB_REPORT_FILE);
    let failing = serde_json::json!({
        "verdict":"fail",
        "dead_code":{"findings":[
            {"rule":"unused-export","details":{"introduced":true,"path":"unused.ts","export_name":"unused"},"actions":[]},
            {"rule":"unused-export","details":{"introduced":false,"path":"old.ts"},"actions":[]}
        ]}
    });
    std::fs::write(&report, failing.to_string()).unwrap();
    for cmd in ["git commit", "git push", "git -c a.b=c push"] {
        check(cmd, &[], "deny");
    }
    for cmd in ["echo hello", "git log commit-message.txt", "git stash push"] {
        assert!(check(cmd, &[], "allow").is_empty());
    }
    for status in ["2", "124"] {
        check("git push", &[("FALLOW_STUB_STATUS", status)], "allow");
    }
    check("git push", &[("PATH", "/usr/bin:/bin")], "allow");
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
