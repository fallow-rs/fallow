//! `migrate v4` on a project that `migrate v4` of Fallow 3.59 changed.

#![allow(
    clippy::unwrap_used,
    reason = "tests use unwrap to keep fixture setup concise"
)]

use std::fs;
use std::path::Path;

use crate::common::{parse_json, run_fallow_raw_in_dir};
use crate::migrate_tests::write_clone_pair;

/// Fallow 3 skipped test files, and its migration does not write that to the
/// config. Without the test patterns, v4 reports the clones in these files.
#[test]
fn a_project_that_fallow_3_migrated_keeps_its_test_files_out() {
    const PATTERNS: [&str; 4] = [
        "**/*.test.*",
        "**/*.spec.*",
        "**/__tests__/**",
        "**/__mocks__/**",
    ];
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let pkg = root.join("pkg");
    fs::create_dir(&pkg).unwrap();
    let base = |ignore: &[&str], keys: &[&str], defaults: bool| {
        serde_json::json!({"version":4,"duplication":{"settings":{
            "mode":"exact","production":false,"type_aware":false,"thresholds":{
                "min_tokens":18,"min_lines":5,"min_occurrences":2,"threshold":null,
                "tests":{"ignore":false},
                "normalization":{"ignore_identifiers":false,"locals_only":false,
                    "ignore_string_values":false,"ignore_numeric_values":false,
                    "consistent_identifiers":false},
                "ignore_imports":true,"cross_language":false,"skip_local":false,
                "ignore_symlinks":false,"ignore_defaults":defaults,
                "ignore":ignore,"ignored_clones":[]}},
            "normalized_clone_fingerprints":keys}})
        .to_string()
    };
    let read = |path: &Path| -> serde_json::Value {
        serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
    };
    let run = |dir: &Path, args: &[&str]| {
        run_fallow_raw_in_dir(dir, &[args, &["--format", "json", "--quiet"]].concat())
    };
    let clones = |dir: &Path| {
        let output = run(dir, &["duplication"]);
        assert_ne!(output.code, 2, "{}", output.stdout);
        parse_json(&output)["findings"].as_array().unwrap().len()
    };
    for project in [root, pkg.as_path()] {
        let full = write_clone_pair(project);
        if project != root {
            fs::write(root.join("package.json"), r#"{"workspaces":["pkg"]}"#).unwrap();
        }
        let source = fs::read_to_string(project.join("b.js")).unwrap();
        for name in ["three", "four"] {
            let copy = source.replace("two", name);
            fs::write(project.join(format!("{name}.test.js")), copy).unwrap();
        }
        // The clone key has the number of instances.
        let in_tests = full.replace(":2", ":4");
        for (settings, ignore, keys, defaults, added) in [
            ("", vec![], vec![full.as_str()], true, true),
            (
                r#","ignore":["**/gen/**"]"#,
                vec!["**/gen/**"],
                vec![&full],
                true,
                true,
            ),
            (r#","ignoreDefaults":true"#, vec![], vec![&full], true, true),
            (
                r#","ignoreDefaults":false"#,
                vec![],
                vec![&in_tests],
                false,
                false,
            ),
            // Only v4 can accept a clone that needs the test files.
            ("", vec![], vec![&in_tests], true, false),
        ] {
            let config = root.join(".fallowrc.json");
            let text = format!(
                r#"{{"baselines":{{"duplication":"base.json"}},"duplication":{{"mode":"exact","minTokens":18,"ignoreSymlinks":false{settings}}}}}"#
            );
            fs::write(&config, text).unwrap();
            fs::write(project.join("base.json"), base(&ignore, &keys, defaults)).unwrap();
            assert_eq!(run(project, &["duplication"]).code, 2, "{settings}");

            let migrate = ["migrate", "v4", "--write"];
            let mut first = run(root, &migrate);
            if project != root {
                assert_eq!(run(project, &migrate).code, 0);
            }
            assert_eq!(first.code, 0, "{}", first.stdout);
            let notes = parse_json(&first)["notes"].to_string();
            assert_eq!(notes.contains("Fallow 3.59 writes this state"), added);
            let after = fs::read_to_string(&config).unwrap();
            for dir in [root, project] {
                first = run(dir, &migrate);
                assert_eq!(parse_json(&first)["changes"], serde_json::json!([]));
            }
            assert_eq!(fs::read_to_string(&config).unwrap(), after);

            let mut expected = ignore.clone();
            if added {
                expected.extend(PATTERNS);
            }
            let duplication = &read(&config)["duplication"];
            let list = duplication.get("ignore").cloned();
            assert_eq!(
                list.unwrap_or(serde_json::json!([])),
                serde_json::json!(expected)
            );
            assert_eq!(duplication["tests"]["ignore"], false);
            let saved = read(&project.join("base.json"));
            let saved = &saved["duplication"]["settings"]["thresholds"]["ignore"];
            assert_eq!(saved, &serde_json::json!(expected));
            assert_eq!(clones(project), 0, "{settings}: {keys:?}");
        }
        fs::remove_file(root.join(".fallowrc.json")).unwrap();
        fs::remove_file(project.join("base.json")).unwrap();
        for name in ["a.js", "b.js", "three.test.js", "four.test.js"] {
            fs::remove_file(project.join(name)).unwrap();
        }
    }
}

/// The first migration writes `tests.ignore` to the parent, so the config
/// that extends it needs no copy.
#[test]
fn a_second_migration_does_not_copy_an_inherited_test_setting() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let full = write_clone_pair(root);
    let parent = r#"{"duplicates":{"ignoreDefaults":false}}"#;
    fs::write(root.join("shared.json"), parent).unwrap();
    let config = r#"{"extends":["./shared.json"],"baselines":{"dupes":"base.json"}}"#;
    fs::write(root.join(".fallowrc.json"), config).unwrap();
    let saved = serde_json::json!({"normalized_clone_fingerprints":[full]});
    fs::write(root.join("base.json"), saved.to_string()).unwrap();
    for expected in [3, 0] {
        let args = ["migrate", "v4", "--write", "--format", "json", "--quiet"];
        let output = run_fallow_raw_in_dir(root, &args);
        assert_eq!(output.code, 0, "{}", output.stdout);
        let changes = &parse_json(&output)["changes"];
        assert_eq!(changes.as_array().unwrap().len(), expected, "{changes}");
    }
}

fn migrate(root: &Path) -> serde_json::Value {
    let args = ["migrate", "v4", "--write", "--format", "json", "--quiet"];
    let output = run_fallow_raw_in_dir(root, &args);
    assert_eq!(output.code, 0, "{}", output.stdout);
    parse_json(&output)["changes"].clone()
}

/// The number of files that the duplication run analyzed.
fn analyzed_files(root: &Path) -> u64 {
    let args = ["duplication", "--format", "json", "--quiet"];
    let output = run_fallow_raw_in_dir(root, &args);
    assert_ne!(output.code, 2, "{}", output.stdout);
    parse_json(&output)["stats"]["total_files"]
        .as_u64()
        .unwrap()
}

/// Write two test files with one clone and accept it with `config`.
fn save_test_clone(root: &Path, config: &str) {
    write_clone_pair(root);
    for name in ["a", "b"] {
        let from = root.join(format!("{name}.js"));
        fs::rename(from, root.join(format!("{name}.test.js"))).unwrap();
    }
    fs::write(root.join(".fallowrc.json"), config).unwrap();
    let save = ["duplication", "--save-baseline", "base.json", "--quiet"];
    assert_ne!(run_fallow_raw_in_dir(root, &save).code, 2);
}

/// Without a mode, the migration adds the test patterns before it reads the
/// baseline. They must not hide the clones that v4 accepted.
#[test]
fn a_v4_baseline_with_accepted_test_clones_keeps_the_test_files() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    save_test_clone(root, r#"{"duplication":{"tests":{"ignore":false}}}"#);
    let saved = fs::read_to_string(root.join("base.json")).unwrap();
    for duplication in [r#","duplication":{"tests":{"ignore":false}}"#, ""] {
        let config = format!(r#"{{"baselines":{{"duplication":"base.json"}}{duplication}}}"#);
        fs::write(root.join(".fallowrc.json"), config).unwrap();
        migrate(root);
        assert_eq!(migrate(root), serde_json::json!([]));
        assert_eq!(fs::read_to_string(root.join("base.json")).unwrap(), saved);
        assert_eq!(analyzed_files(root), 2, "{duplication}");
    }
}

/// A package with its own config says nothing about the shared config, and a
/// baseline that agrees with the shared config settles it.
#[test]
fn a_package_does_not_change_the_shared_config_of_its_siblings() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (pkg, shared) = (root.join("pkg"), root.join("shared"));
    save_test_clone(&pkg, r#"{"duplication":{"tests":{"ignore":false}}}"#);
    save_test_clone(&shared, r#"{"duplication":{"mode":"exact"}}"#);
    fs::remove_file(shared.join(".fallowrc.json")).unwrap();
    fs::write(
        root.join("package.json"),
        r#"{"workspaces":["pkg","shared"]}"#,
    )
    .unwrap();
    let config = r#"{"baselines":{"duplication":"base.json"},"duplication":{"mode":"exact"}}"#;
    fs::write(root.join(".fallowrc.json"), config).unwrap();
    for own_config in [true, false] {
        if !own_config {
            fs::remove_file(pkg.join(".fallowrc.json")).unwrap();
        }
        assert_eq!(migrate(root), serde_json::json!([]), "{own_config}");
        assert_eq!(analyzed_files(&shared), 0);
    }
}

/// Fallow 3.59 migrates a parent config on its own and records the settings of
/// the parent, also when a child config changes them.
#[test]
fn a_baseline_of_a_parent_config_gets_the_settings_of_the_child() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_clone_pair(root);
    let parent =
        r#"{"duplication":{"mode":"exact","ignoreSymlinks":false,"tests":{"ignore":false}}}"#;
    fs::write(root.join(".fallowrc.json"), parent).unwrap();
    let save = ["duplication", "--save-baseline", "base.json", "--quiet"];
    assert_ne!(run_fallow_raw_in_dir(root, &save).code, 2);
    let parent = r#"{"baselines":{"duplication":"base.json"},"duplication":{"mode":"exact","ignoreSymlinks":false}}"#;
    fs::write(root.join("shared.json"), parent).unwrap();
    let child =
        r#"{"extends":["./shared.json"],"duplication":{"minTokens":20,"ignore":["**/gen/**"]}}"#;
    fs::write(root.join(".fallowrc.json"), child).unwrap();
    migrate(root);
    assert_eq!(analyzed_files(root), 2);
    assert_eq!(migrate(root), serde_json::json!([]));
}
