#![expect(clippy::unwrap_used, reason = "tests unwrap to keep assertions short")]

use std::process::ExitCode;
use tempfile::tempdir;

use super::tests::opts;
use super::{
    HookAgentArg, Mode, SettingsOutcome, SetupHooksFlags, build_hooks_status, execute_agent_hooks,
    merge_claude_settings, render_hooks_status_json, rendered_gate_script, run_setup_hooks,
};

#[test]
fn edited_managed_gate_script_survives_reinstall_and_uninstall_without_force() {
    let tmp = tempdir().unwrap();
    let mut install = opts(tmp.path());
    install.agent = Some(HookAgentArg::Claude);
    assert_eq!(run_setup_hooks(&install), ExitCode::SUCCESS);

    let script_path = tmp.path().join(".claude/hooks/fallow-gate.sh");
    let settings_path = tmp.path().join(".claude/settings.json");
    let original_settings = std::fs::read_to_string(&settings_path).unwrap();
    let edited = format!(
        "{}\n# local note\n",
        std::fs::read_to_string(&script_path).unwrap()
    );
    std::fs::write(&script_path, &edited).unwrap();

    let reinstall_err = execute_agent_hooks(&install, Mode::Install).unwrap_err();
    assert!(
        reinstall_err.contains("fallow-gate.sh") && reinstall_err.contains("--force"),
        "{reinstall_err}"
    );
    assert_eq!(std::fs::read_to_string(&script_path).unwrap(), edited);
    assert_eq!(
        std::fs::read_to_string(&settings_path).unwrap(),
        original_settings
    );

    let mut uninstall = opts(tmp.path());
    uninstall.agent = Some(HookAgentArg::Claude);
    uninstall.flags = uninstall.flags.with(SetupHooksFlags::UNINSTALL);
    let uninstall_err = execute_agent_hooks(&uninstall, Mode::Uninstall).unwrap_err();
    assert!(
        uninstall_err.contains("fallow-gate.sh") && uninstall_err.contains("--force"),
        "{uninstall_err}"
    );
    assert_eq!(std::fs::read_to_string(&script_path).unwrap(), edited);
    assert_eq!(
        std::fs::read_to_string(&settings_path).unwrap(),
        original_settings
    );

    let mut forced_install = install;
    forced_install.flags = forced_install.flags.with(SetupHooksFlags::FORCE);
    assert_eq!(run_setup_hooks(&forced_install), ExitCode::SUCCESS);
    assert_eq!(
        std::fs::read_to_string(&script_path).unwrap(),
        rendered_gate_script()
    );

    std::fs::write(&script_path, &edited).unwrap();
    let mut forced_uninstall = uninstall;
    forced_uninstall.flags = forced_uninstall.flags.with(SetupHooksFlags::FORCE);
    assert_eq!(run_setup_hooks(&forced_uninstall), ExitCode::SUCCESS);
    assert!(!script_path.exists());
}

#[test]
fn settings_merge_force_backs_up_malformed_settings_byte_for_byte() {
    let tmp = tempdir().unwrap();
    std::fs::create_dir_all(tmp.path().join(".claude")).unwrap();
    let path = tmp.path().join(".claude/settings.json");
    let backup = tmp.path().join(".claude/settings.json.fallow-bak");

    let invalid_json = b"{ invalid json\n";
    std::fs::write(&path, invalid_json).unwrap();
    let dry = merge_claude_settings(&path, false, true, true).unwrap();
    assert!(matches!(dry, SettingsOutcome::Created));
    assert!(!backup.exists());
    assert_eq!(std::fs::read(&path).unwrap(), invalid_json);

    let outcome = merge_claude_settings(&path, false, true, false).unwrap();
    assert!(matches!(outcome, SettingsOutcome::Created));
    assert_eq!(std::fs::read(&backup).unwrap(), invalid_json);
    assert!(
        std::fs::read_to_string(&path)
            .unwrap()
            .contains("\"$schema\"")
    );

    let invalid_utf8: &[u8] = &[0xff, 0xfe, 0xfd];
    std::fs::write(&path, invalid_utf8).unwrap();
    std::fs::remove_file(&backup).unwrap();
    let outcome = merge_claude_settings(&path, false, true, false).unwrap();
    assert!(matches!(outcome, SettingsOutcome::Created));
    assert_eq!(std::fs::read(&backup).unwrap(), invalid_utf8);
    assert!(
        std::fs::read_to_string(&path)
            .unwrap()
            .contains("\"$schema\"")
    );
}

/// A handler that stays in the settings after the script is gone reports an
/// error for each command of the session.
#[test]
fn uninstall_keeps_the_script_when_settings_are_invalid() {
    let tmp = tempdir().unwrap();
    let mut o = opts(tmp.path());
    o.agent = Some(HookAgentArg::Claude);
    assert_eq!(run_setup_hooks(&o), ExitCode::SUCCESS);
    let settings = tmp.path().join(".claude/settings.json");
    let script = tmp.path().join(".claude/hooks/fallow-gate.sh");
    let commented = format!("// local\n{}", std::fs::read_to_string(&settings).unwrap());
    std::fs::write(&settings, &commented).unwrap();

    for flags in [
        SetupHooksFlags::UNINSTALL,
        SetupHooksFlags::UNINSTALL.with(SetupHooksFlags::FORCE),
    ] {
        o.flags = flags;
        let err = execute_agent_hooks(&o, Mode::Uninstall).unwrap_err();
        assert!(err.contains("is not valid JSON"), "{err}");
        assert!(script.is_file());
        assert_eq!(std::fs::read_to_string(&settings).unwrap(), commented);
    }

    // A JSON escape can hide the name of the script.
    let escaped = commented.replace("fallow-gate", "fallow\\u002dgate");
    std::fs::write(&settings, &escaped).unwrap();
    execute_agent_hooks(&o, Mode::Uninstall).unwrap_err();
    assert!(script.is_file());

    // Invalid settings without a fallow handler do not keep the script.
    std::fs::write(&settings, "// local\n{}").unwrap();
    execute_agent_hooks(&o, Mode::Uninstall).unwrap();
    assert!(!script.exists());
}

/// The commands of the `PreToolUse` handlers with the matcher of their group.
fn pretool_handlers(settings: &serde_json::Value) -> Vec<(Option<&str>, &str)> {
    settings["hooks"]["PreToolUse"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|group| {
            let matcher = group["matcher"].as_str();
            group["hooks"]
                .as_array()
                .into_iter()
                .flatten()
                .map(move |handler| (matcher, handler["command"].as_str().unwrap()))
        })
        .collect()
}

/// Codex reads the matcher as a regular expression. The gate must run only for
/// `Bash`, so a wider group of the user does not get the handler.
#[test]
fn codex_handler_stays_under_the_bash_matcher() {
    const LINT: &str = "bun run lint";
    let wide = "^Bash$|^apply_patch$";
    let tmp = tempdir().unwrap();
    let mut o = opts(tmp.path());
    o.agent = Some(HookAgentArg::Codex);
    assert_eq!(run_setup_hooks(&o), ExitCode::SUCCESS);
    let path = tmp.path().join(".codex/hooks.json");
    let read = || -> serde_json::Value {
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap()
    };
    let mut seed = read();
    let group = &mut seed["hooks"]["PreToolUse"][0];
    group["matcher"] = wide.into();
    group["hooks"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({ "type": "command", "command": LINT }));
    std::fs::write(&path, seed.to_string()).unwrap();

    assert_eq!(run_setup_hooks(&o), ExitCode::SUCCESS);
    let result = read();
    let handlers = pretool_handlers(&result);
    assert_eq!(handlers.len(), 2);
    assert_eq!(handlers[0], (Some(wide), LINT));
    assert_eq!(handlers[1].0, Some("^Bash$"));
}

/// A user can change the matcher of the group with the fallow handler. An
/// install then leaves one handler that covers `Bash` and `Monitor`, and an
/// uninstall removes it.
#[test]
fn install_and_uninstall_find_the_handler_under_each_matcher() {
    const LINT: &str = "bun run lint";
    let old = "$CLAUDE_PROJECT_DIR/.claude/hooks/fallow-gate.sh";
    let new = super::PROJECT_FALLOW_HANDLER_COMMAND;
    let both = Some("Bash|Monitor");
    let group = |matcher: &str, commands: &[&str]| {
        let hooks: Vec<_> = commands
            .iter()
            .map(|command| serde_json::json!({ "type": "command", "command": command }))
            .collect();
        serde_json::json!({ "matcher": matcher, "hooks": hooks })
    };
    for (groups, installed) in [
        // The fallow group gets the new matcher.
        (vec![group("Bash", &[old])], vec![(both, new)]),
        // The handler of the user keeps its matcher.
        (
            vec![group("Bash", &[LINT, old])],
            vec![(Some("Bash"), LINT), (both, new)],
        ),
        // A wider matcher of the user stays.
        (
            vec![group("Bash|Monitor|PowerShell", &[old, LINT])],
            vec![
                (Some("Bash|Monitor|PowerShell"), LINT),
                (Some("Bash|Monitor|PowerShell"), new),
            ],
        ),
        (
            vec![group("*", &[old]), group("Bash", &[old, LINT])],
            vec![(Some("*"), new), (Some("Bash"), LINT)],
        ),
        // A group of another tool does not keep the handler.
        (
            vec![group("Edit", &[LINT, old]), group("Bash", &[LINT])],
            vec![(Some("Edit"), LINT), (Some("Bash"), LINT), (both, new)],
        ),
    ] {
        let tmp = tempdir().unwrap();
        let path = tmp.path().join(".claude/settings.json");
        let mut o = opts(tmp.path());
        o.agent = Some(HookAgentArg::Claude);
        assert_eq!(run_setup_hooks(&o), ExitCode::SUCCESS);
        let user_handlers: Vec<_> = installed
            .iter()
            .copied()
            .filter(|(_, command)| *command == LINT)
            .collect();
        let seed = serde_json::json!({ "hooks": { "PreToolUse": groups } });
        let read = || -> serde_json::Value {
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap()
        };

        std::fs::write(&path, seed.to_string()).unwrap();
        for _ in 0..2 {
            assert_eq!(run_setup_hooks(&o), ExitCode::SUCCESS);
            assert_eq!(pretool_handlers(&read()), installed, "install on {seed}");
        }

        std::fs::write(&path, seed.to_string()).unwrap();
        o.flags = SetupHooksFlags::UNINSTALL;
        assert_eq!(run_setup_hooks(&o), ExitCode::SUCCESS);
        assert_eq!(
            pretool_handlers(&read()),
            user_handlers,
            "uninstall on {seed}"
        );
    }
}

#[test]
fn hooks_status_reports_user_edited_for_modified_managed_git_and_claude_hooks() {
    let tmp = tempdir().unwrap();
    std::fs::create_dir_all(tmp.path().join(".git/hooks")).unwrap();
    let git_opts = crate::init::GitHooksInstallOptions {
        root: tmp.path(),
        dry_run: false,
        force: false,
        prune_baselines: false,
    };
    crate::init::execute_git_hooks_install(&git_opts).unwrap();

    let mut claude_opts = opts(tmp.path());
    claude_opts.agent = Some(HookAgentArg::Claude);
    assert_eq!(run_setup_hooks(&claude_opts), ExitCode::SUCCESS);

    let git_hook = tmp.path().join(".git/hooks/pre-commit");
    let git_edited = format!(
        "{}\n# local note\n",
        std::fs::read_to_string(&git_hook).unwrap()
    );
    std::fs::write(&git_hook, git_edited).unwrap();

    let claude_script = tmp.path().join(".claude/hooks/fallow-gate.sh");
    let claude_edited = format!(
        "{}\n# local note\n",
        std::fs::read_to_string(&claude_script).unwrap()
    );
    std::fs::write(&claude_script, claude_edited).unwrap();

    let report = build_hooks_status(tmp.path());
    let json: serde_json::Value = serde_json::from_str(
        &render_hooks_status_json(&report, crate::json_style::JsonStyle::Compact).unwrap(),
    )
    .unwrap();
    assert_eq!(json["hooks"]["git"]["user_edited"], true, "{json}");
    assert_eq!(json["hooks"]["git"]["installed"], false, "{json}");
    assert_eq!(json["hooks"]["claude"]["user_edited"], true, "{json}");
    assert_eq!(json["hooks"]["claude"]["installed"], false, "{json}");
}

#[test]
fn edited_gate_scope_is_detected_and_refused_without_force() {
    let tmp = tempdir().unwrap();
    let mut install = opts(tmp.path());
    install.agent = Some(HookAgentArg::Claude);
    assert_eq!(run_setup_hooks(&install), ExitCode::SUCCESS);

    let script_path = tmp.path().join(".claude/hooks/fallow-gate.sh");
    let edited = std::fs::read_to_string(&script_path).unwrap().replacen(
        "GATE_SCOPE='project'",
        "GATE_SCOPE='user'",
        1,
    );
    std::fs::write(&script_path, &edited).unwrap();

    let status = build_hooks_status(tmp.path());
    assert!(status.claude.user_edited);
    assert!(!status.claude.installed);

    let mut uninstall = opts(tmp.path());
    uninstall.agent = Some(HookAgentArg::Claude);
    uninstall.flags = uninstall.flags.with(SetupHooksFlags::UNINSTALL);
    let err = execute_agent_hooks(&uninstall, Mode::Uninstall).unwrap_err();
    assert!(
        err.contains("fallow-gate.sh") && err.contains("--force"),
        "{err}"
    );
    assert_eq!(std::fs::read_to_string(&script_path).unwrap(), edited);
}

#[test]
fn multi_harness_agent_install_and_uninstall_refuse_atomically_on_edited_gate() {
    use crate::agent_install::{
        AgentInstallFlags, AgentInstallOptions, AgentUninstallFlags, AgentUninstallOptions,
        HarnessArg, run_agent_install, run_agent_uninstall,
    };

    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let harnesses = [HarnessArg::Claude, HarnessArg::Codex];

    let install_opts = AgentInstallOptions {
        root,
        harnesses: &harnesses,
        flags: AgentInstallFlags::ROOT_EXPLICIT,
        without: &[],
        strict: None,
        local_only: None,
        guardrails: crate::agent_install::guardrails::Request::NewSetup,
    };
    assert_eq!(
        run_agent_install(
            &install_opts,
            fallow_config::OutputFormat::Human,
            crate::json_style::JsonStyle::Compact,
        ),
        ExitCode::SUCCESS
    );

    let claude_script = root.join(".claude/hooks/fallow-gate.sh");
    let edited = format!(
        "{}\n# local note\n",
        std::fs::read_to_string(&claude_script).unwrap()
    );
    std::fs::write(&claude_script, &edited).unwrap();

    let codex_hooks = root.join(".codex/hooks.json");
    let codex_script = root.join(".codex/hooks/fallow-gate.sh");
    let agents_md = root.join("AGENTS.md");
    let before_codex_hooks = std::fs::read_to_string(&codex_hooks).unwrap();
    let before_codex_script = std::fs::read_to_string(&codex_script).unwrap();
    let before_agents = std::fs::read_to_string(&agents_md).unwrap();

    let uninstall_opts = AgentUninstallOptions {
        root,
        harnesses: &harnesses,
        flags: AgentUninstallFlags::ROOT_EXPLICIT,
    };
    assert_eq!(
        run_agent_uninstall(
            &uninstall_opts,
            fallow_config::OutputFormat::Human,
            crate::json_style::JsonStyle::Compact,
        ),
        crate::exit_codes::exit_invalid_input()
    );
    assert_eq!(std::fs::read_to_string(&claude_script).unwrap(), edited);
    assert_eq!(
        std::fs::read_to_string(&codex_hooks).unwrap(),
        before_codex_hooks
    );
    assert_eq!(
        std::fs::read_to_string(&codex_script).unwrap(),
        before_codex_script
    );
    assert_eq!(std::fs::read_to_string(&agents_md).unwrap(), before_agents);

    // Fresh repo with an edited Claude gate must not write Codex files on multi-harness install.
    let fresh = tempdir().unwrap();
    let fresh_root = fresh.path();
    std::fs::create_dir_all(fresh_root.join(".claude/hooks")).unwrap();
    std::fs::write(fresh_root.join(".claude/hooks/fallow-gate.sh"), &edited).unwrap();
    let fresh_install = AgentInstallOptions {
        root: fresh_root,
        harnesses: &harnesses,
        flags: AgentInstallFlags::ROOT_EXPLICIT,
        without: &[],
        strict: None,
        local_only: None,
        guardrails: crate::agent_install::guardrails::Request::NewSetup,
    };
    assert_eq!(
        run_agent_install(
            &fresh_install,
            fallow_config::OutputFormat::Human,
            crate::json_style::JsonStyle::Compact,
        ),
        crate::exit_codes::exit_invalid_input()
    );
    assert!(!fresh_root.join(".codex").exists());
    assert!(!fresh_root.join("AGENTS.md").exists());
    assert!(!fresh_root.join(".agents").exists());
}

#[test]
fn settings_backup_refuses_unreadable_file_existing_backup_preserves_mode_and_backs_up_grok() {
    let tmp = tempdir().unwrap();
    std::fs::create_dir_all(tmp.path().join(".claude")).unwrap();
    let path = tmp.path().join(".claude/settings.json");
    let backup = tmp.path().join(".claude/settings.json.fallow-bak");

    // Existing backup must not be overwritten.
    std::fs::write(&path, "{ invalid json\n").unwrap();
    std::fs::write(&backup, "previous backup\n").unwrap();
    let err = merge_claude_settings(&path, false, true, false).unwrap_err();
    assert!(err.contains("fallow-bak"), "{err}");
    assert_eq!(
        std::fs::read_to_string(&backup).unwrap(),
        "previous backup\n"
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ invalid json\n");
    std::fs::remove_file(&backup).unwrap();

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        // Preserve 0600 permissions on backup.
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        merge_claude_settings(&path, false, true, false).unwrap();
        let backup_mode = std::fs::metadata(&backup).unwrap().permissions().mode() & 0o777;
        assert_eq!(backup_mode, 0o600);
        std::fs::remove_file(&backup).unwrap();

        // Refuse unreadable (write-only 0200) file even under --force.
        std::fs::write(&path, "{ secret\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o200)).unwrap();
        let unreadable_err = merge_claude_settings(&path, false, true, false).unwrap_err();
        assert!(unreadable_err.contains("settings.json"), "{unreadable_err}");
        assert!(!backup.exists());
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ secret\n");
    }

    // Grok (.cursor/hooks.json) backs up malformed settings under --force.
    std::fs::create_dir_all(tmp.path().join(".cursor")).unwrap();
    let grok_path = tmp.path().join(".cursor/hooks.json");
    let grok_backup = tmp.path().join(".cursor/hooks.json.fallow-bak");
    std::fs::write(&grok_path, "{ broken grok\n").unwrap();
    let mut grok_opts = opts(tmp.path());
    grok_opts.agent = Some(HookAgentArg::Grok);
    grok_opts.flags = grok_opts.flags.with(SetupHooksFlags::FORCE);
    assert_eq!(run_setup_hooks(&grok_opts), ExitCode::SUCCESS);
    assert_eq!(
        std::fs::read_to_string(&grok_backup).unwrap(),
        "{ broken grok\n"
    );
}

#[test]
fn legacy_v3_git_pruning_hook_is_unmodified_in_status_and_uninstall() {
    let tmp = tempdir().unwrap();
    std::fs::create_dir_all(tmp.path().join(".git/hooks")).unwrap();
    let git_opts = crate::init::GitHooksInstallOptions {
        root: tmp.path(),
        dry_run: false,
        force: false,
        prune_baselines: true,
    };
    crate::init::execute_git_hooks_install(&git_opts).unwrap();

    let hook_path = tmp.path().join(".git/hooks/pre-commit");
    let v3_prune_hook = std::fs::read_to_string(&hook_path)
        .unwrap()
        .replacen(
            crate::init::GIT_HOOK_MARKER,
            "# Generated by fallow hooks install --target git.",
            1,
        )
        .replacen(
            "elif run_fallow config baselines prune --quiet; then",
            "elif run_fallow baselines prune --quiet; then",
            1,
        );
    std::fs::write(&hook_path, v3_prune_hook).unwrap();

    let status = build_hooks_status(tmp.path());
    assert!(status.git.installed);
    assert!(!status.git.user_edited);

    let uninstall_opts = crate::init::GitHooksUninstallOptions {
        root: tmp.path(),
        dry_run: false,
        force: false,
    };
    crate::init::execute_git_hooks_uninstall(&uninstall_opts).unwrap();
    assert!(!hook_path.exists());
}

fn render_historical_template(template: &str, user: bool, shell_event: bool) -> String {
    template
        .replace("@@FALLOW_INSTALLER_VERSION@@", "3.59.1")
        .replace(
            "@@FALLOW_GATE_SCOPE@@",
            if user { "user" } else { "project" },
        )
        .replace(
            "@@FALLOW_GATE_EVENT@@",
            if shell_event {
                "beforeShellExecution"
            } else {
                "PreToolUse"
            },
        )
        .replace(
            "@@FALLOW_GATE_BIN@@",
            if user { "/usr/local/bin/fallow" } else { "" },
        )
        .replace("@@FALLOW_GATE_STRICT@@", "")
        .replace("@@FALLOW_GATE_LOCAL_ONLY@@", "")
}

fn assert_historical_template_round_trip(rev: &str, template: &str, has_event: bool) {
    use super::{GateScope, is_unmodified_gate_script};

    // Releases before v3.49.0 wrote one script for both scopes.
    let has_scope = template.contains("@@FALLOW_GATE_SCOPE@@");
    let events: &[bool] = if has_event { &[false, true] } else { &[false] };
    for &shell_event in events {
        for (user, scope, opposite) in [
            (false, GateScope::Project, GateScope::User),
            (true, GateScope::User, GateScope::Project),
        ] {
            let rendered = render_historical_template(template, user, shell_event);
            assert!(
                is_unmodified_gate_script(&rendered, scope, shell_event),
                "untouched {rev} (user={user}, shell_event={shell_event}) must be recognized"
            );
            assert_eq!(
                is_unmodified_gate_script(&rendered, opposite, shell_event),
                !has_scope,
                "only a template with a scope is rejected in the other scope: {rev}"
            );
            let edited = format!("{rendered}\n# local note\n");
            assert!(
                !is_unmodified_gate_script(&edited, scope, shell_event),
                "edited {rev} must be rejected"
            );
        }
    }

    let project_rendered = render_historical_template(template, false, false);
    let tmp = tempdir().unwrap();
    let script_path = tmp.path().join(".claude/hooks/fallow-gate.sh");
    std::fs::create_dir_all(script_path.parent().unwrap()).unwrap();
    std::fs::write(&script_path, &project_rendered).unwrap();
    let mut install = opts(tmp.path());
    install.agent = Some(HookAgentArg::Claude);
    assert_eq!(run_setup_hooks(&install), ExitCode::SUCCESS);
    assert_eq!(
        std::fs::read_to_string(&script_path).unwrap(),
        rendered_gate_script()
    );

    std::fs::write(&script_path, &project_rendered).unwrap();
    let mut uninstall = opts(tmp.path());
    uninstall.agent = Some(HookAgentArg::Claude);
    uninstall.flags = uninstall.flags.with(SetupHooksFlags::UNINSTALL);
    assert_eq!(run_setup_hooks(&uninstall), ExitCode::SUCCESS);
    assert!(!script_path.exists());
}

#[test]
fn untouched_historical_gate_templates_upgrade_and_uninstall() {
    // The first release of each template.
    for (rev, has_event) in [
        ("v2.46.0", false),
        ("v2.48.1", false),
        ("v2.94.0", false),
        ("v3.13.0", false),
        ("v3.22.0", false),
        ("v3.32.0", false),
        ("v3.33.0", false),
        ("v3.34.0", false),
        ("v3.36.0", false),
        ("v3.38.0", false),
        ("v3.40.0", false),
        ("v3.43.0", false),
        ("v3.44.0", false),
        ("v3.45.0", false),
        ("v3.49.0", false),
        ("v3.50.0", false),
        ("v3.52.0", false),
        ("v3.53.0", false),
        ("v3.54.0", false),
        ("2bd9b12ed19", true),
        ("v4.0.1", true),
        ("v4.1.0", true),
        ("v4.2.0", true),
    ] {
        let Ok(out) = std::process::Command::new("git")
            .args([
                "show",
                &format!("{rev}:crates/cli/src/setup_hooks/fallow-gate.sh"),
            ])
            .output()
        else {
            continue;
        };
        if !out.status.success() {
            continue;
        }
        let template = String::from_utf8(out.stdout).unwrap();
        assert_historical_template_round_trip(rev, &template, has_event);
    }
}
