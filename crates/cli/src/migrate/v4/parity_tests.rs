//! Pin the plan before the CLI adds its common report envelope.

use super::{NamedFiles, REPORT_READERS_NOTE, json_plan, parity_cases, plan};
use serde_json::json;
use std::fs;

#[test]
fn shared_v4_migration_plans() {
    parity_cases::check(|root, preserve, expected, name| {
        let output = &expected["output"];
        match plan(root, None, &NamedFiles::default(), preserve) {
            Ok(plan) => {
                assert_eq!(expected["exit"], 0, "{name}");
                let mut notes = output["notes"].as_array().unwrap().clone();
                notes.insert(plan.notes.len(), REPORT_READERS_NOTE.into());
                assert_eq!(
                    json_plan(&plan, false).unwrap(),
                    json!({
                        "kind": output["kind"],
                        "dry_run": output["dry_run"],
                        "changes": output["changes"],
                        "notes": notes,
                    }),
                    "{name}"
                );
            }
            Err(message) => {
                assert_eq!(expected["exit"], 2, "{name}: {message}");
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
            for token in
                source.split(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '_' | ':'))
            {
                let Some((name, member)) = token.split_once("::") else {
                    continue;
                };
                let allowed = match name {
                    "fallow_io" => true,
                    "fallow_types" => member.starts_with("security_rules::"),
                    "crate" => matches!(
                        member.split("::").next(),
                        Some(
                            "regression"
                                | "error"
                                | "cli_args"
                                | "DispatchContext"
                                | "migrate"
                                | "common"
                        )
                    ),
                    _ => !name.starts_with("fallow_"),
                };
                assert!(
                    allowed,
                    "{} must use v4_support for {token}",
                    path.display()
                );
            }
        }
    }
}

#[test]
fn downgrade_note_uses_project_rules_after_inheritance_and_renames() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("base.json"),
        r#"{"rules":{"complexity":"error","unused-enum-member":"warn"}}"#,
    )
    .unwrap();
    fs::write(
        root.join(".fallowrc.json"),
        r#"{
            "extends":"./base.json",
            "rules":{"duplicate-exports":"off","route-collision":"warn"},
            "overrides":[{"files":["tests/**"],"rules":{"unresolved-import":"off"}}]
        }"#,
    )
    .unwrap();

    let preview = plan(root, None, &NamedFiles::default(), false).unwrap();
    let note = preview
        .notes
        .iter()
        .find(|note| note.contains("unresolved-import"))
        .unwrap();
    for code in [
        "high-cyclomatic-complexity",
        "long-file",
        "unused-enum-member",
        "duplicate-export",
        "route-collision",
    ] {
        assert!(!note.contains(code), "{note}");
    }
    preview.apply().unwrap();
    let second = plan(root, None, &NamedFiles::default(), false).unwrap();
    assert!(second.changes().is_empty());
    assert!(second.notes.contains(note));
}
