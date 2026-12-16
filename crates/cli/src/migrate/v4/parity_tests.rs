//! Pin the plan before the CLI adds its common report envelope.

use super::{json_plan, parity_cases, plan};
use serde_json::json;
use std::fs;

#[test]
fn shared_v4_migration_plans() {
    parity_cases::check(|root, preserve, expected, name| {
        let output = &expected["output"];
        match plan(root, None, None, preserve) {
            Ok(plan) => {
                assert_eq!(expected["exit"], 0, "{name}");
                assert_eq!(
                    json_plan(&plan, false),
                    json!({
                        "kind": output["kind"],
                        "dry_run": output["dry_run"],
                        "changes": output["changes"],
                        "notes": output["notes"],
                    }),
                    "{name}"
                );
            }
            Err(message) => {
                assert_eq!(
                    expected["exit"],
                    fallow_output::exit_code::EXIT_INVALID_INPUT,
                    "{name}: {message}"
                );
                assert_eq!(output["message"], message, "{name}");
            }
        }
    });
}

#[test]
fn shared_migration_uses_the_adapter_for_branch_specific_apis() {
    let dir = parity_cases::migration_dir();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|ext| ext == "rs") {
            let source = fs::read_to_string(&path).unwrap();
            for api in [
                "config",
                "engine",
                "types::rules",
                "types::suppress",
                "output::text_diff",
            ] {
                assert!(
                    !source.contains(&format!("fallow_{api}::")),
                    "{} must use v4_support",
                    path.display()
                );
            }
        }
    }
}
