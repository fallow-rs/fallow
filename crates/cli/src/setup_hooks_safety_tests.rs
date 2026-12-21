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
