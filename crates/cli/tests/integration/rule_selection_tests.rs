//! Selection after migration to v4 rule names.

use crate::common::{
    copy_fixture, parse_json, run_fallow_in_root, run_fallow_raw, strip_volatile_fields,
};

#[test]
fn only_rules_excludes_unselected_react_findings() {
    let dir = copy_fixture("prop-drilling");
    std::fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{"rules":{"prop-drilling":"error"}}"#,
    )
    .unwrap();
    let all = run_fallow_in_root("dead-code", dir.path(), &["--format", "json", "--quiet"]);
    assert!(
        parse_json(&all)["findings"]
            .as_array()
            .is_some_and(|items| items.iter().any(|f| f["rule"] == "prop-drilling")),
        "the fixture must have a prop-drilling finding"
    );
    let narrowed = run_fallow_in_root(
        "dead-code",
        dir.path(),
        &["--only-rules", "unused-file", "--format", "json", "--quiet"],
    );
    assert!(
        parse_json(&narrowed)["findings"]
            .as_array()
            .is_some_and(|items| items.iter().all(|f| f["rule"] == "unused-file")),
        "{}",
        narrowed.stdout
    );
    assert_eq!(narrowed.code, 0, "{}", narrowed.stderr);
}

/// Migrated scripts must select the same rules as their v3 flags.
#[test]
fn migrated_scripts_select_the_v3_rules() {
    let dir = copy_fixture("basic-project");
    let root = dir.path();
    let scripts = [
        "fallow dead-code --unused-exports --unused-deps",
        "fallow check --unused-files --unused-types",
        "fallow dead-code --stale-suppressions",
        "fallow architecture --cycles --boundaries",
    ];
    let mut manifest: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(root.join("package.json")).unwrap()).unwrap();
    manifest["scripts"] = scripts
        .iter()
        .enumerate()
        .map(|(index, script)| (format!("s{index}"), serde_json::json!(script)))
        .collect::<serde_json::Map<_, _>>()
        .into();
    std::fs::write(
        root.join("package.json"),
        serde_json::to_string_pretty(&manifest).unwrap(),
    )
    .unwrap();
    std::fs::write(root.join(".fallowrc.json"), "{}\n").unwrap();

    let migrate = run_fallow_raw(&["migrate", "v4", "--write", "--root", root.to_str().unwrap()]);
    assert_eq!(migrate.code, 0, "{}", migrate.stderr);
    // The config rewrite has its own tests. Restore the config so that the
    // report compares only the rewritten scripts.
    std::fs::write(root.join(".fallowrc.json"), "{}\n").unwrap();
    let migrated: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(root.join("package.json")).unwrap()).unwrap();

    let run = |script: &str| {
        let words: Vec<&str> = script.split_whitespace().skip(1).collect();
        let mut args = words[1..].to_vec();
        args.extend(["--format", "json", "--quiet"]);
        let output = run_fallow_in_root(words[0], root, &args);
        let mut json = parse_json(&output);
        strip_volatile_fields(&mut json);
        (output.code, json)
    };
    let expected = [
        "fallow dead-code --only-rules unused-export,unused-deps,misplaced-deps",
        "fallow dead-code --only-rules unused-file,unused-type",
        "fallow dead-code --only-rules suppressions",
        "fallow architecture --only-rules cycles,boundaries",
    ];
    for (index, old) in expected.iter().enumerate() {
        let new = migrated["scripts"][format!("s{index}")].as_str().unwrap();
        assert!(new.contains("--only-rules"), "{new}");
        assert_eq!(run(old), run(new), "{old} => {new}");
    }
}
