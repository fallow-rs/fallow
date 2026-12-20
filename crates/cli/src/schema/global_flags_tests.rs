use clap::CommandFactory;

use crate::Cli;

use super::build_cli_schema;

#[test]
fn global_flags_expose_nullable_command_support() {
    let cmd = Cli::command();
    let schema = build_cli_schema(&cmd);
    let flags = schema["global_flags"].as_array().unwrap();
    let find_flag = |name: &str| {
        flags
            .iter()
            .find(|f| f["name"].as_str() == Some(name))
            .unwrap_or_else(|| panic!("global_flags missing {name}"))
    };

    // Positional `path` and bare-run-only options stay in `global_flags` with `null`.
    let path_flag = find_flag("path");
    assert!(path_flag.get("command_support").is_some());
    assert!(path_flag["command_support"].is_null());

    let only_flag = find_flag("--only-analyses");
    assert!(only_flag.get("command_support").is_some());
    assert!(only_flag["command_support"].is_null());

    // Every clap global option exposes its `GLOBAL_OPTION_SUPPORT` row.
    let mut root = Cli::command();
    root.build();
    for arg in root.get_arguments().filter(|arg| arg.is_global_set()) {
        let name = format!("--{}", arg.get_long().expect("global arg has long"));
        let flag = find_flag(&name);
        let support = &flag["command_support"];
        assert!(
            support["default"]["status"].is_string(),
            "{name} must expose command_support.default.status"
        );
        assert!(
            support["commands"].is_array(),
            "{name} must expose command_support.commands"
        );
    }

    let doctor_entry = |flag_name: &str| {
        find_flag(flag_name)["command_support"]["commands"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["command"] == "doctor")
            .unwrap_or_else(|| panic!("{flag_name} missing doctor command_support entry"))
            .clone()
    };

    for ignored_flag in ["--no-cache", "--threads"] {
        assert_eq!(
            find_flag(ignored_flag)["command_support"]["default"]["status"],
            "supported"
        );
        let entry = doctor_entry(ignored_flag);
        assert_eq!(entry["status"], "ignored", "{ignored_flag}");
        assert!(
            entry["reason"]
                .as_str()
                .is_some_and(|reason| !reason.is_empty()),
            "{ignored_flag} should carry an ignored reason"
        );
    }

    for rejected_flag in ["--performance", "--type-aware"] {
        let entry = doctor_entry(rejected_flag);
        assert_eq!(entry["status"], "rejected", "{rejected_flag}");
        assert!(
            entry["message"]
                .as_str()
                .is_some_and(|message| !message.is_empty()),
            "{rejected_flag} should carry a rejection message"
        );
    }
}
