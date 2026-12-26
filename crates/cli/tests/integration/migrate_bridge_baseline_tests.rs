//! `migrate v4` on a project that `migrate v4` of Fallow 3.59 changed.

#![allow(
    clippy::unwrap_used,
    reason = "tests use unwrap to keep fixture setup concise"
)]

use std::fs;
use std::path::Path;

use serde_json::Value;

use crate::common::{CommandOutput, parse_json, run_fallow_raw_in_dir};
use crate::migrate_tests::write_clone_pair;

/// Fallow 3 skipped test files, and its migration does not write that to the
/// config. Without the test patterns, v4 reports the clones in these files.
#[test]
fn a_project_that_fallow_3_migrated_keeps_its_test_files_out() {
    const PATTERNS: [&str; 1] = ["**/*.test.*"];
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

/// Write two test files with one clone and accept it with `config` and `args`.
fn save_test_clone(root: &Path, config: &str, args: &[&str]) {
    write_clone_pair(root);
    for name in ["a", "b"] {
        let from = root.join(format!("{name}.js"));
        fs::rename(from, root.join(format!("{name}.test.js"))).unwrap();
    }
    fs::write(root.join(".fallowrc.json"), config).unwrap();
    let save = ["duplication", "--save-baseline", "base.json", "--quiet"];
    assert_ne!(run_fallow_raw_in_dir(root, &[&save, args].concat()).code, 2);
}

/// Without a mode, the migration adds the test patterns before it reads the
/// baseline. They must not hide the clones that v4 accepted, also when a
/// command line option replaced a config value for the save.
#[test]
fn a_v4_baseline_with_accepted_test_clones_keeps_the_test_files() {
    const TESTS: &str = r#""tests":{"ignore":false}"#;
    const PINNED: &str = r#""mode":"exact","ignoreSymlinks":false"#;
    let pinned_tests = format!("{PINNED},{TESTS}");
    for (saved_with, args, config) in [
        (TESTS, &[][..], TESTS),
        (TESTS, &[], ""),
        (TESTS, &["--mode", "loose"], ""),
        (&pinned_tests, &["--mode", "loose"], PINNED),
        (&pinned_tests, &[], PINNED),
        (
            r#""mode":"exact","ignoreSymlinks":false,"minTokens":5000,"tests":{"ignore":false}"#,
            &["--min-tokens", "20"],
            r#""mode":"exact","ignoreSymlinks":false,"minTokens":5000"#,
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        save_test_clone(
            root,
            &format!(r#"{{"duplication":{{{saved_with}}}}}"#),
            args,
        );
        let saved = fs::read_to_string(root.join("base.json")).unwrap();
        let config =
            format!(r#"{{"baselines":{{"duplication":"base.json"}},"duplication":{{{config}}}}}"#);
        fs::write(root.join(".fallowrc.json"), config).unwrap();
        migrate(root);
        assert_eq!(migrate(root), serde_json::json!([]));
        assert_eq!(fs::read_to_string(root.join("base.json")).unwrap(), saved);
        let run = ["duplication", "--format", "json", "--quiet"];
        let report = parse_json(&run_fallow_raw_in_dir(root, &[&run, args].concat()));
        assert_eq!(report["stats"]["total_files"], 2, "{args:?}: {report}");
        assert_eq!(report["findings"], serde_json::json!([]));
    }
}

/// An early Fallow 3.59 baseline can name its section `deadCode`. Each analysis
/// that uses the file must make the same edit.
#[test]
fn a_shared_baseline_file_gets_one_edit() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_clone_pair(root);
    let config = root.join(".fallowrc.json");
    let old = r#"{"duplication":{"mode":"exact","ignoreSymlinks":false,"tests":{"ignore":false}}}"#;
    fs::write(&config, old).unwrap();
    for command in ["dead-code", "duplication"] {
        let save = [command, "--save-baseline", "base.json", "--quiet"];
        assert_ne!(run_fallow_raw_in_dir(root, &save).code, 2);
    }
    let file = root.join("base.json");
    let saved = fs::read_to_string(&file).unwrap();
    fs::write(&file, saved.replace("\"dead_code\"", "\"deadCode\"")).unwrap();
    let new = r#"{"baselines":{"deadCode":"base.json","duplication":"base.json"},"duplication":{"mode":"exact","ignoreSymlinks":false}}"#;
    fs::write(&config, new).unwrap();
    assert_eq!(migrate(root).as_array().unwrap().len(), 2);
    assert_eq!(migrate(root), serde_json::json!([]));
    assert_eq!(analyzed_files(root), 2);
}

/// A native v4 baseline in a project with no v3 test files must not be
/// overwritten when the config changes a detection setting such as `minTokens`.
#[test]
fn a_native_v4_baseline_without_matching_test_files_is_not_rewritten() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_clone_pair(root);
    let config = root.join(".fallowrc.json");
    fs::write(
        &config,
        r#"{"baselines":{"duplication":"dup.json"},"duplication":{"minTokens":10,"minLines":3,"tests":{"ignore":false}}}"#,
    )
    .unwrap();
    let save = ["duplication", "--save-baseline", "dup.json", "--quiet"];
    assert_ne!(run_fallow_raw_in_dir(root, &save).code, 2);
    let saved = fs::read_to_string(root.join("dup.json")).unwrap();
    fs::write(
        &config,
        r#"{"baselines":{"duplication":"dup.json"},"duplication":{"minTokens":12,"minLines":3,"tests":{"ignore":false}}}"#,
    )
    .unwrap();
    assert_eq!(run_json(root, &["duplication"]).code, 2);
    assert_eq!(migrate(root), serde_json::json!([]));
    assert_eq!(fs::read_to_string(root.join("dup.json")).unwrap(), saved);
    assert_eq!(run_json(root, &["duplication"]).code, 2);
}

/// The settings of a baseline file are user input. An unknown name can start
/// with any character.
#[test]
fn an_unknown_setting_in_a_baseline_does_not_stop_the_migration() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_clone_pair(root);
    fs::write(root.join("sample.test.js"), "export const t = 1;\n").unwrap();
    let config = root.join(".fallowrc.json");
    let old = r#"{"duplication":{"mode":"exact","ignoreSymlinks":false,"tests":{"ignore":false}}}"#;
    fs::write(&config, old).unwrap();
    let save = ["duplication", "--save-baseline", "base.json", "--quiet"];
    assert_ne!(run_fallow_raw_in_dir(root, &save).code, 2);
    let file = root.join("base.json");
    let saved = fs::read_to_string(&file).unwrap();
    let unknown = saved.replace(
        "\"min_tokens\"",
        "\"élan\": 1, \"x_élan_\": 1, \"min_tokens\"",
    );
    assert_ne!(unknown, saved);
    fs::write(&file, unknown).unwrap();
    let new = r#"{"baselines":{"duplication":"base.json"},"duplication":{"mode":"exact","ignoreSymlinks":false}}"#;
    fs::write(&config, new).unwrap();
    migrate(root);
    assert_eq!(analyzed_files(root), 2);
}

/// A command can name a config that no package finds on its own.
#[test]
fn a_config_that_a_command_names_repairs_the_package_baselines() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let pkg = root.join("pkg");
    write_clone_pair(&pkg);
    let config = root.join("other.json");
    let named = ["--config", config.to_str().unwrap()];
    let old = r#"{"duplication":{"mode":"exact","ignoreSymlinks":false,"tests":{"ignore":false}}}"#;
    fs::write(&config, old).unwrap();
    let run = |dir: &Path, args: &[&str]| {
        let output = run_fallow_raw_in_dir(dir, &[args, &named, &["--quiet"]].concat());
        assert_ne!(output.code, 2, "{args:?}: {}", output.stderr);
        output
    };
    run(&pkg, &["duplication", "--save-baseline", "base.json"]);
    fs::write(root.join("package.json"), r#"{"workspaces":["pkg"]}"#).unwrap();
    let new = r#"{"baselines":{"duplication":"base.json"},"duplication":{"mode":"exact","ignoreSymlinks":false}}"#;
    fs::write(&config, new).unwrap();
    for dir in [root, pkg.as_path()] {
        run(dir, &["migrate", "v4", "--write"]);
    }
    let report = parse_json(&run(&pkg, &["duplication", "--format", "json"]));
    assert_eq!(report["stats"]["total_files"], 2);
    assert_eq!(report["findings"], serde_json::json!([]));
}

/// A package with its own config says nothing about the shared config, and a
/// baseline that agrees with the shared config settles it.
#[test]
fn a_package_does_not_change_the_shared_config_of_its_siblings() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (pkg, shared) = (root.join("pkg"), root.join("shared"));
    save_test_clone(&pkg, r#"{"duplication":{"tests":{"ignore":false}}}"#, &[]);
    save_test_clone(&shared, r#"{"duplication":{"mode":"exact"}}"#, &[]);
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
    fs::write(root.join("sample.test.js"), "export const t = 1;\n").unwrap();
    let parent =
        r#"{"duplication":{"mode":"exact","ignoreSymlinks":false,"tests":{"ignore":false}}}"#;
    fs::write(root.join(".fallowrc.json"), parent).unwrap();
    let save = ["duplication", "--save-baseline", "base.json", "--quiet"];
    assert_ne!(run_fallow_raw_in_dir(root, &save).code, 2);
    let parent = r#"{"baselines":{"duplication":"base.json"},"duplication":{"mode":"exact","ignoreSymlinks":false}}"#;
    fs::write(root.join("shared.json"), parent).unwrap();
    let saved = fs::read_to_string(root.join("base.json")).unwrap();
    for section in [
        r#""minTokens":20,"ignore":["**/gen/**"]"#,
        r#""ignoreSymlinks":true"#,
    ] {
        fs::write(root.join("base.json"), &saved).unwrap();
        let child = format!(r#"{{"extends":["./shared.json"],"duplication":{{{section}}}}}"#);
        fs::write(root.join(".fallowrc.json"), child).unwrap();
        migrate(root);
        assert_eq!(analyzed_files(root), 2, "{section}");
        assert_eq!(migrate(root), serde_json::json!([]), "{section}");
    }
}

/// The error of an incompatible baseline names a command that repairs it.
#[test]
fn the_printed_command_repairs_a_baseline_with_other_settings() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let full = write_clone_pair(root);
    let config = root.join(".fallowrc.json");
    let migrated =
        r#"{"duplication":{"mode":"exact","ignoreSymlinks":false,"tests":{"ignore":false}}}"#;
    let save = ["duplication", "--save-baseline", "base.json", "--quiet"];
    let check = ["duplication", "--baseline", "base.json"];
    let convert = ["migrate", "v4", "--write", "--baseline", "base.json"];
    let save_command = "fallow duplication --save-baseline base.json";
    for (before, after, keeps_clone) in [
        // The defaults of v4 are different, and they find the same clone.
        (migrated, "{}", true),
        (migrated, r#"{"duplication":{"minTokens":5000}}"#, false),
        (
            migrated,
            r#"{"duplication":{"mode":"exact","minTokens":5000,"ignoreSymlinks":false,"tests":{"ignore":false},
                "ignore":["**/*.test.*","**/*.spec.*","**/__tests__/**","**/__mocks__/**"]}}"#,
            false,
        ),
        // V4 saved these settings, so no migration can change them.
        (
            r#"{"duplication":{"minTokens":20}}"#,
            r#"{"duplication":{"minTokens":30}}"#,
            false,
        ),
    ] {
        fs::write(&config, before).unwrap();
        assert_ne!(run_fallow_raw_in_dir(root, &save).code, 2);
        fs::write(&config, after).unwrap();
        let error = run_json(root, &check);
        assert_eq!(error.code, 2, "{after}");
        assert!(error.stdout.contains(save_command), "{}", error.stdout);
        let names_migration = error
            .stdout
            .contains("fallow migrate v4 --baseline base.json --write");
        assert_eq!(names_migration, before == migrated, "{}", error.stdout);

        let saved = fs::read_to_string(root.join("base.json")).unwrap();
        let report = run_json(root, &convert);
        assert_eq!(report.code, 0, "{}", report.stdout);
        let next = fs::read_to_string(root.join("base.json")).unwrap();
        assert!(next.contains(&full));
        assert_eq!(next != saved, keeps_clone, "{after}");
        assert_eq!(report.stdout.contains(save_command), !keeps_clone);
        if keeps_clone {
            let report = run_json(root, &check);
            assert_eq!(report.code, 0, "{}", report.stdout);
            assert_eq!(parse_json(&report)["findings"], serde_json::json!([]));
        }
    }

    fs::write(root.join("other.json"), migrated).unwrap();
    let error = run_json(root, &[&check[..], &["--config", "other.json"]].concat());
    let command = "fallow duplication --config other.json --save-baseline base.json";
    assert!(error.stdout.contains(command), "{}", error.stdout);
}

/// A command option can give a baseline the settings of a parent config. Such
/// a baseline passes, so the migration must not change it.
#[test]
fn a_baseline_with_the_settings_of_an_option_stays_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_clone_pair(root);
    let parent = r#"{"baselines":{"duplication":"base.json"},"duplication":{"mode":"loose","ignoreSymlinks":false,
        "tests":{"ignore":false},"ignore":["**/*.test.*","**/*.spec.*","**/__tests__/**","**/__mocks__/**"]}}"#;
    fs::write(root.join("shared.json"), parent).unwrap();
    let child = r#"{"extends":["./shared.json"],"duplication":{"mode":"exact"}}"#;
    fs::write(root.join(".fallowrc.json"), child).unwrap();
    let check = ["duplication", "--mode", "loose"];
    let save = [&check[..], &["--save-baseline", "base.json"]].concat();
    assert_ne!(run_json(root, &save).code, 2);
    let report = run_json(root, &["migrate", "v4", "--write"]);
    assert_eq!(parse_json(&report)["changes"], serde_json::json!([]));
    let command = "fallow migrate v4 --write --baseline base.json";
    assert!(report.stdout.contains(command), "{}", report.stdout);
    assert_eq!(run_json(root, &check).code, 0);

    // The command of the step does not ask for the same command again.
    let convert = ["migrate", "v4", "--write", "--baseline", "base.json"];
    let report = run_json(root, &convert);
    assert!(!report.stdout.contains(command), "{}", report.stdout);
    let save = "fallow duplication --save-baseline base.json";
    assert!(report.stdout.contains(save), "{}", report.stdout);
}

fn run_json(root: &Path, args: &[&str]) -> CommandOutput {
    run_fallow_raw_in_dir(root, &[args, &["--format", "json", "--quiet"]].concat())
}

/// V4 skips all test files, and Fallow 3 skipped only four patterns. A gate
/// must keep the v3 file set, or the migration must name the settings.
#[test]
fn a_duplication_gate_does_not_lose_its_test_files_without_a_message() {
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    enum Expected {
        /// The migration adds the settings.
        Added,
        /// The migration changes nothing, and the user copies the printed settings.
        Step,
        /// The config already settles the file set.
        Settled { analyzed: u64 },
    }
    use Expected::{Added, Settled, Step};
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_clone_pair(&root.join("tests"));
    // One of the four patterns of v3 skips this file.
    let extra = format!("export const extra = {:?};", (0..100).collect::<Vec<_>>());
    fs::write(root.join("extra.test.ts"), extra).unwrap();
    let extends = r#"{"extends":"./base.json"}"#;
    let written = r#"{"duplication":{"mode":"exact","threshold":5,"ignoreSymlinks":false}}"#;
    let v4 = r#"{"duplication":{"mode":"exact","threshold":5}}"#;
    for (child, parent, expected) in [
        (
            r#"{"extends":"./base.json","duplicates":{"mode":"exact","threshold":5}}"#,
            "{}",
            Added,
        ),
        (
            r#"{"extends":"./base.json","duplicates":{"mode":"exact"}}"#,
            r#"{"duplicates":{"threshold":5}}"#,
            Added,
        ),
        // The list of the child replaces the list that the parent gets.
        (
            r#"{"extends":"./base.json","duplicates":{"ignore":["**/gen/**"]}}"#,
            r#"{"duplicates":{"mode":"mild","threshold":5}}"#,
            Added,
        ),
        // Fallow 3.59 or a user of v4 can have written these states.
        (written, "{}", Step),
        (extends, written, Step),
        (
            r#"{"extends":"./base.json","duplication":{"mode":"exact","ignore":["**/gen/**"]}}"#,
            written,
            Step,
        ),
        (v4, "{}", Step),
        (extends, v4, Step),
        (
            r#"{"extends":"./base.json","duplication":{"threshold":5}}"#,
            "{}",
            Step,
        ),
        // Only v4 has the key `tests.ignore`.
        (
            r#"{"duplication":{"mode":"exact","threshold":5,"ignoreSymlinks":false,"tests":{"ignore":true}}}"#,
            "{}",
            Settled { analyzed: 0 },
        ),
        (
            extends,
            r#"{"duplication":{"mode":"exact","threshold":5,"tests":{"ignore":false}}}"#,
            Settled { analyzed: 3 },
        ),
    ] {
        fs::write(root.join(".fallowrc.json"), child).unwrap();
        fs::write(root.join("base.json"), parent).unwrap();
        let report = run_json(root, &["migrate", "v4", "--write"]);
        assert_eq!(report.code, 0, "{}", report.stdout);
        let report = parse_json(&report);
        let step = printed_settings(&report);
        assert_eq!(step.is_some(), expected == Step, "{child}: {report}");
        let unchanged = report["changes"] == serde_json::json!([]);
        assert_eq!(unchanged, expected != Added, "{child}: {report}");
        if let Some(settings) = step {
            assert_eq!(analyzed_files(root), 0, "{child}");
            let mut config: Value = serde_json::from_str(child).unwrap();
            for (key, value) in settings["duplication"].as_object().unwrap() {
                config["duplication"][key] = value.clone();
            }
            fs::write(root.join(".fallowrc.json"), config.to_string()).unwrap();
        }
        let analyzed = match expected {
            Added | Step => 2,
            Settled { analyzed } => analyzed,
        };
        assert_eq!(analyzed_files(root), analyzed, "{child}");
        let gate = run_json(root, &["duplication"]).code;
        assert_eq!(gate, i32::from(analyzed > 0), "{child}");
        let again = parse_json(&run_json(root, &["migrate", "v4", "--write"]));
        assert_eq!(again["changes"], serde_json::json!([]), "{child}");
        assert_eq!(printed_settings(&again), None, "{child}");
    }
}

const TEST_FILES_STEP: &str = "To keep the v3 file set, set these values in the config: `";

/// The JSON in the step for a config that does not settle its file set.
fn printed_settings(report: &Value) -> Option<Value> {
    let notes = report["notes"].as_array()?;
    let (_, rest) = notes
        .iter()
        .find_map(|note| note.as_str()?.split_once(TEST_FILES_STEP))?;
    serde_json::from_str(rest.split('`').next()?).ok()
}

/// A v4 baseline without the test files shows that v4 used the config. Other
/// settings would make the baseline incompatible.
#[test]
fn a_gate_with_a_v4_baseline_gets_the_step_for_its_test_files() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let package = root.join("pkg");
    write_clone_pair(&package.join("tests"));
    let config = r#"{"baselines":{"duplication":"base.json"},"duplication":{"mode":"exact","threshold":5,"ignoreSymlinks":false}}"#;
    fs::write(root.join(".fallowrc.json"), config).unwrap();
    fs::write(root.join("package.json"), r#"{"workspaces":["pkg"]}"#).unwrap();
    fs::write(package.join("package.json"), r#"{"name":"pkg"}"#).unwrap();
    for project in [root, package.as_path()] {
        let save = ["duplication", "--save-baseline", "base.json"];
        assert_eq!(run_json(project, &save).code, 0);
        let report = parse_json(&run_json(root, &["migrate", "v4", "--write"]));
        assert_eq!(report["changes"], serde_json::json!([]));
        let notes = report["notes"].to_string();
        assert!(notes.contains(TEST_FILES_STEP), "{notes}");
        assert!(notes.contains("save each duplication baseline again"));
        assert_eq!(run_json(project, &["duplication"]).code, 0);
        fs::remove_file(project.join("base.json")).unwrap();
    }
}

/// Only v4 has `tests.ignore`. The four patterns of v3 would remove these files
/// from the gate, and the baseline of the package would not fit the config.
#[test]
fn an_explicit_test_setting_keeps_the_file_set_of_a_gate() {
    for (parent, preserve) in [
        (
            r#"{"baselines":{"duplication":"base.json"},"duplication":{"mode":"exact","threshold":5,"tests":{"ignore":false}}}"#,
            false,
        ),
        (
            r#"{"duplication":{"mode":"exact","threshold":5,"tests":{"ignore":false}}}"#,
            true,
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write_clone_pair(&root.join("src/__tests__"));
        let package = root.join("pkg");
        write_clone_pair(&package);
        fs::write(root.join("package.json"), r#"{"workspaces":["pkg"]}"#).unwrap();
        fs::write(package.join("package.json"), r#"{"name":"pkg"}"#).unwrap();
        fs::write(
            root.join(".fallowrc.json"),
            r#"{"extends":"./shared.json"}"#,
        )
        .unwrap();
        fs::write(root.join("shared.json"), parent).unwrap();
        if !preserve {
            let save = ["duplication", "--save-baseline", "base.json"];
            assert_ne!(run_json(&package, &save).code, 2);
        }
        let check = ["duplication", "--no-baseline"];
        let files = || parse_json(&run_json(root, &check))["stats"]["total_files"].clone();
        let before = files();
        let mut convert = vec!["migrate", "v4", "--write"];
        if preserve {
            convert.push("--preserve-v3-defaults");
        }
        assert_eq!(run_json(root, &convert).code, 0);
        assert_eq!(files(), before, "{parent}");
        assert_eq!(run_json(root, &check).code, 1, "{parent}");
        if !preserve {
            assert_ne!(run_json(&package, &["duplication"]).code, 2);
        }
    }
}

/// The migration cannot edit a package, so the project config must get the v3
/// file set. Without these settings, the gate passes after the package update.
#[test]
fn a_gate_of_a_package_with_v3_names_keeps_its_test_files() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_clone_pair(&root.join("tests"));
    let package = root.join("node_modules/@acme/fallow-config");
    fs::create_dir_all(&package).unwrap();
    fs::write(package.join("package.json"), r#"{"main":"fallow.json"}"#).unwrap();
    for (v3, v4) in [
        (
            r#"{"duplicates":{"threshold":5}}"#,
            r#"{"duplication":{"threshold":5}}"#,
        ),
        // The resolver gives the v4 name to this section.
        (
            r#"{"duplicates":{"mode":"exact","threshold":5}}"#,
            r#"{"duplication":{"mode":"exact","threshold":5}}"#,
        ),
    ] {
        let config = r#"{"extends":"npm:@acme/fallow-config"}"#;
        fs::write(root.join(".fallowrc.json"), config).unwrap();
        fs::write(package.join("fallow.json"), v3).unwrap();
        let report = run_json(root, &["migrate", "v4", "--write"]);
        assert_eq!(report.code, 0, "{}", report.stdout);
        assert!(!report.stdout.contains(TEST_FILES_STEP));
        assert_eq!(migrate(root), serde_json::json!([]), "{v3}");
        fs::write(package.join("fallow.json"), v4).unwrap();
        assert_eq!(analyzed_files(root), 2, "{v3}");
        assert_eq!(run_json(root, &["duplication"]).code, 1, "{v3}");
    }
}

/// The migration of 4.0.0-rc.1 wrote this state for a v3 config with `extends`.
/// No gate fails here, so only a note can show the smaller file set.
#[test]
fn a_baseline_without_the_test_files_gets_a_note() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_clone_pair(&root.join("tests"));
    fs::write(root.join("base.json"), "{}").unwrap();
    let note = "The duplication baseline excludes all detected test files";
    for (duplication, expected) in [
        (r#"{"mode":"exact"}"#, true),
        (r#"{"mode":"exact","tests":{"ignore":true}}"#, false),
    ] {
        let config = format!(
            r#"{{"extends":"./base.json","duplication":{duplication},"baselines":{{"duplication":"saved.json"}}}}"#
        );
        fs::write(root.join(".fallowrc.json"), config).unwrap();
        let save = ["duplication", "--save-baseline", "saved.json"];
        assert_eq!(run_json(root, &save).code, 0);
        let report = run_json(root, &["migrate", "v4", "--write"]);
        assert_eq!(report.code, 0, "{}", report.stdout);
        assert_eq!(report.stdout.contains(note), expected, "{}", report.stdout);
        assert_eq!(parse_json(&report)["changes"], serde_json::json!([]));
        assert_eq!(run_json(root, &["duplication"]).code, 0);
    }
}

/// The migration records changed settings in the baseline. It must not accept
/// a clone that only the new settings report.
#[test]
fn a_clone_that_new_settings_report_stays_a_finding() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let accepted = write_clone_pair(root);
    for name in ["three", "four"] {
        let source = format!(
            "export function {name}(q) {{\n  const left = q.map((z) => z.w * 3);\n  const right = left.join('-');\n  console.log(right, left);\n  return right;\n}}\n"
        );
        fs::write(root.join(format!("{name}.js")), source).unwrap();
    }
    let config = root.join(".fallowrc.json");
    let old = r#"{"duplication":{"mode":"exact","ignoreSymlinks":false,"tests":{"ignore":false}}}"#;
    fs::write(&config, old).unwrap();
    let save = ["duplication", "--save-baseline", "base.json", "--quiet"];
    assert_ne!(run_fallow_raw_in_dir(root, &save).code, 2);
    let changed = r#"{"baselines":{"duplication":"base.json"},"duplication":{
        "mode":"exact","ignoreSymlinks":false,"minTokens":20,"minLines":4,"tests":{"ignore":false},
        "ignore":["**/*.test.*","**/*.spec.*","**/__tests__/**","**/__mocks__/**"]}}"#;
    fs::write(&config, changed).unwrap();
    migrate(root);
    let saved: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(root.join("base.json")).unwrap()).unwrap();
    let saved = &saved["duplication"];
    assert_eq!(saved["settings"]["thresholds"]["min_tokens"], 20);
    assert_eq!(
        saved["normalized_clone_fingerprints"],
        serde_json::json!([accepted])
    );
    let report = run_fallow_raw_in_dir(root, &["duplication", "--format", "json", "--quiet"]);
    let findings = parse_json(&report)["findings"].clone();
    assert_eq!(findings.as_array().unwrap().len(), 1, "{findings}");
}

/// A package run repairs only its baseline. The run that changes the shared
/// config must still name the patterns.
#[test]
fn the_shared_config_run_prints_the_note_after_a_package_run() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let pkg = root.join("pkg");
    write_clone_pair(&pkg);
    fs::write(pkg.join("sample.test.js"), "export const t = 1;\n").unwrap();
    fs::write(pkg.join("sample.spec.js"), "export const s = 1;\n").unwrap();
    let config = root.join(".fallowrc.json");
    fs::write(
        &config,
        r#"{"duplication":{"mode":"exact","ignoreSymlinks":false,"tests":{"ignore":false}}}"#,
    )
    .unwrap();
    let save = ["duplication", "--save-baseline", "base.json", "--quiet"];
    assert_ne!(run_fallow_raw_in_dir(&pkg, &save).code, 2);
    fs::write(root.join("package.json"), r#"{"workspaces":["pkg"]}"#).unwrap();
    let shared = r#"{"baselines":{"duplication":"base.json"},"duplication":{"mode":"exact","ignoreSymlinks":false}}"#;
    fs::write(&config, shared).unwrap();
    assert_eq!(migrate(&pkg)[0]["path"], "base.json");
    assert_eq!(fs::read_to_string(&config).unwrap(), shared);
    let args = ["migrate", "v4", "--write", "--format", "json", "--quiet"];
    let output = run_fallow_raw_in_dir(root, &args);
    let notes = parse_json(&output)["notes"].to_string();
    assert!(
        notes.contains("remove the patterns from duplication.ignore"),
        "{notes}"
    );
    assert_eq!(analyzed_files(&pkg), 2);
}
