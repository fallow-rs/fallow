//! The unused-file cascade filter.
//!
//! The fixture has one unused file, `src/dead.ts`. Another unused file uses
//! some of its exports, so the export analysis also reads `src/dead.ts`. By
//! default the report lists the unused file and hides the export findings in
//! it. `--show-cascade` and the `showCascade` config key keep them.

use super::common::{copy_fixture, parse_analysis, run_fallow, run_fallow_in_root};

const FIXTURE: &str = "cascade-unused-file";
const DEAD_FILE: &str = "src/dead.ts";

fn json_args<'a>(extra: &[&'a str]) -> Vec<&'a str> {
    let mut args = vec!["--format", "json", "--quiet"];
    args.extend_from_slice(extra);
    args
}

fn dead_code_json(root: &std::path::Path, extra: &[&str]) -> serde_json::Value {
    let output = run_fallow_in_root("dead-code", root, &json_args(extra));
    assert!(
        output.code == 0 || output.code == 1,
        "dead-code failed: {}",
        output.stderr
    );
    parse_analysis(&output)
}

fn paths(json: &serde_json::Value, key: &str) -> Vec<String> {
    json[key]
        .as_array()
        .unwrap_or_else(|| panic!("{key} is an array"))
        .iter()
        .map(|finding| finding["path"].as_str().unwrap().to_owned())
        .collect()
}

fn cascade_paths(json: &serde_json::Value) -> Vec<String> {
    ["unused_exports", "unused_types"]
        .iter()
        .flat_map(|key| paths(json, key))
        .filter(|path| path == DEAD_FILE)
        .collect()
}

/// `total_findings` and each `summary` count agree with the arrays.
fn assert_counts_agree(json: &serde_json::Value) {
    let summary = json["summary"].as_object().expect("summary is an object");
    let mut sum = 0;
    for (key, count) in summary {
        if key == "total_findings" {
            continue;
        }
        let listed = json[key].as_array().map_or(0, Vec::len);
        assert_eq!(count.as_u64(), Some(listed as u64), "summary.{key}");
        sum += listed;
    }
    assert_eq!(json["total_findings"].as_u64(), Some(sum as u64));
    assert_eq!(summary["total_findings"], json["total_findings"]);
}

#[test]
fn default_run_hides_export_findings_of_unused_files() {
    let root = super::common::fixture_path(FIXTURE);
    let json = dead_code_json(&root, &[]);

    assert!(paths(&json, "unused_files").contains(&DEAD_FILE.to_owned()));
    assert_eq!(cascade_paths(&json), Vec::<String>::new());
    assert_eq!(json["cascade_hidden"], 4);
    assert_counts_agree(&json);
}

#[test]
fn a_true_finding_in_a_reachable_file_stays_reported() {
    let root = super::common::fixture_path(FIXTURE);
    let json = dead_code_json(&root, &[]);

    let exports: Vec<_> = json["unused_exports"]
        .as_array()
        .unwrap()
        .iter()
        .map(|finding| {
            format!(
                "{}:{}",
                finding["path"].as_str().unwrap(),
                finding["export_name"].as_str().unwrap()
            )
        })
        .collect();
    assert_eq!(exports, vec!["src/used.ts:liveUnused".to_owned()]);
}

#[test]
fn show_cascade_keeps_the_hidden_findings() {
    let root = super::common::fixture_path(FIXTURE);
    let hidden = dead_code_json(&root, &[]);
    let shown = dead_code_json(&root, &["--show-cascade"]);

    assert_eq!(cascade_paths(&shown).len(), 4);
    assert!(shown.get("cascade_hidden").is_none());
    assert_counts_agree(&shown);
    // The flag adds exactly the findings that the default run counted.
    assert_eq!(
        shown["total_findings"].as_u64().unwrap() - hidden["total_findings"].as_u64().unwrap(),
        hidden["cascade_hidden"].as_u64().unwrap()
    );
}

#[test]
fn show_cascade_config_key_matches_the_flag() {
    let dir = copy_fixture(FIXTURE);
    std::fs::write(
        dir.path().join(".fallowrc.json"),
        r#"{"showCascade": true}"#,
    )
    .unwrap();

    let json = dead_code_json(dir.path(), &[]);

    assert_eq!(cascade_paths(&json).len(), 4);
    assert!(json.get("cascade_hidden").is_none());
}

#[test]
fn file_suppression_of_the_unused_file_keeps_its_findings_hidden() {
    let dir = copy_fixture(FIXTURE);
    let dead = dir.path().join(DEAD_FILE);
    let source = std::fs::read_to_string(&dead).unwrap();
    std::fs::write(
        &dead,
        format!("// fallow-ignore-file unused-file\n{source}"),
    )
    .unwrap();

    let json = dead_code_json(dir.path(), &[]);

    assert!(!paths(&json, "unused_files").contains(&DEAD_FILE.to_owned()));
    assert_eq!(cascade_paths(&json), Vec::<String>::new());
    assert_eq!(json["cascade_hidden"], 4);
    assert_eq!(json["stale_suppressions"].as_array().map_or(0, Vec::len), 0);
}

#[test]
fn line_suppression_in_an_unused_file_is_not_stale() {
    let dir = copy_fixture(FIXTURE);
    let dead = dir.path().join(DEAD_FILE);
    let source = std::fs::read_to_string(&dead).unwrap().replace(
        "export const deadUnused",
        "// fallow-ignore-next-line unused-export\nexport const deadUnused",
    );
    std::fs::write(&dead, source).unwrap();

    for extra in [&[][..], &["--show-cascade"][..]] {
        let json = dead_code_json(dir.path(), extra);
        assert_eq!(
            json["stale_suppressions"].as_array().map_or(0, Vec::len),
            0,
            "{extra:?}"
        );
        let reported = json["unused_exports"]
            .as_array()
            .unwrap()
            .iter()
            .any(|finding| finding["export_name"] == "deadUnused");
        assert!(!reported, "{extra:?}");
    }
}

#[test]
fn baseline_entries_of_hidden_findings_are_not_stale() {
    let dir = copy_fixture(FIXTURE);
    let baseline = dir.path().join("baseline.json");
    let baseline = baseline.to_str().unwrap();
    let saved = run_fallow_in_root(
        "dead-code",
        dir.path(),
        &json_args(&["--show-cascade", "--save-baseline", baseline]),
    );
    assert!(saved.code == 0 || saved.code == 1, "{}", saved.stderr);

    let output = run_fallow_in_root(
        "dead-code",
        dir.path(),
        &json_args(&["--baseline", baseline, "--fail-on-stale-baseline"]),
    );

    assert_eq!(output.code, 0, "stderr: {}", output.stderr);
    let json = parse_analysis(&output);
    assert_eq!(json["baseline_staleness"]["stale_entries"], 0);
    assert_eq!(json["baseline_staleness"]["gate_trips"], false);
    assert_eq!(json["total_findings"], 0);
}

#[test]
fn fix_offers_no_fix_for_hidden_findings() {
    let fix_targets = |extra: &[&str]| -> Vec<String> {
        let mut args = vec!["--dry-run", "--format", "json", "--quiet"];
        args.extend_from_slice(extra);
        let output = run_fallow("fix", FIXTURE, &args);
        assert_eq!(output.code, 0, "stderr: {}", output.stderr);
        parse_analysis(&output)["fixes"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|fix| fix["path"].as_str().map(str::to_owned))
            .collect()
    };

    assert!(
        !fix_targets(&[])
            .iter()
            .any(|path| path.ends_with(DEAD_FILE))
    );
    assert!(
        fix_targets(&["--show-cascade"])
            .iter()
            .any(|path| path.ends_with(DEAD_FILE))
    );
}

#[test]
fn sarif_lists_only_the_reported_findings() {
    let root = super::common::fixture_path(FIXTURE);
    let json = dead_code_json(&root, &[]);
    let output = run_fallow_in_root("dead-code", &root, &["--format", "sarif", "--quiet"]);
    let sarif: serde_json::Value = serde_json::from_str(&output.stdout).expect("sarif json");

    let results = sarif["runs"][0]["results"].as_array().unwrap();
    assert_eq!(
        results.len() as u64,
        json["total_findings"].as_u64().unwrap()
    );
    assert!(!results.iter().any(|result| {
        result["ruleId"] == "fallow/unused-export"
            && result["locations"][0]["physicalLocation"]["artifactLocation"]["uri"]
                .as_str()
                .is_some_and(|uri| uri.ends_with(DEAD_FILE))
    }));
}

/// SARIF has no result for a hidden finding, so the run `properties` carry
/// the count. The property is absent when nothing is hidden.
#[test]
fn sarif_run_properties_carry_the_hidden_count() {
    let root = super::common::fixture_path(FIXTURE);
    let sarif = |extra: &[&str]| -> serde_json::Value {
        let mut args = vec!["--format", "sarif", "--quiet"];
        args.extend_from_slice(extra);
        let output = run_fallow_in_root("dead-code", &root, &args);
        serde_json::from_str(&output.stdout).expect("sarif json")
    };

    assert_eq!(sarif(&[])["runs"][0]["properties"]["cascadeHidden"], 4);
    let shown = sarif(&["--show-cascade"]);
    assert!(
        shown["runs"][0]["properties"]
            .get("cascadeHidden")
            .is_none()
    );
}

/// The human report lists the findings of unused files with `--show-cascade`,
/// as the JSON report does, and counts them in the summary line. Without the
/// flag, it hides them and the footer names the flag (issue #4832).
#[test]
fn human_output_lists_the_hidden_findings_with_show_cascade() {
    let root = super::common::fixture_path(FIXTURE);
    let human = |extra: &[&str]| {
        let mut args = vec!["--no-cache"];
        args.extend_from_slice(extra);
        run_fallow_in_root("dead-code", &root, &args)
    };

    let hidden = human(&[]);
    assert!(!hidden.stdout.contains("deadUnused"), "{}", hidden.stdout);
    assert!(
        hidden
            .stderr
            .contains("4 findings in unused files are hidden \u{00b7} --show-cascade shows them"),
        "{}",
        hidden.stderr
    );

    let shown = human(&["--show-cascade"]);
    for name in ["deadUsed", "deadUnused", "DeadType"] {
        assert!(shown.stdout.contains(name), "{name}: {}", shown.stdout);
    }
    assert!(
        !shown.stdout.contains("in files already reported as unused"),
        "{}",
        shown.stdout
    );
    assert!(!shown.stderr.contains("--show-cascade"), "{}", shown.stderr);

    let json = dead_code_json(&root, &["--show-cascade"]);
    let exports = json["unused_exports"].as_array().unwrap().len();
    let summary_exports = format!("{exports} export");
    assert!(
        shown.stderr.contains(&summary_exports),
        "summary must count {exports} exports: {}",
        shown.stderr
    );
}

/// Markdown has no entry for a hidden finding, so one line names the count.
#[test]
fn markdown_names_the_hidden_count() {
    let root = super::common::fixture_path(FIXTURE);
    let markdown = |extra: &[&str]| -> String {
        let mut args = vec!["--format", "markdown", "--quiet"];
        args.extend_from_slice(extra);
        run_fallow_in_root("dead-code", &root, &args).stdout
    };
    let note = "_4 findings in unused files are hidden; use `--show-cascade` to list them._";

    assert!(markdown(&[]).contains(note), "{}", markdown(&[]));
    assert!(!markdown(&["--show-cascade"]).contains("--show-cascade"));
}

/// The vital signs measure the code, so they count the hidden findings. The
/// combined run reuses the dead-code results and must give the value of the
/// standalone `health` command.
#[test]
fn vital_signs_count_hidden_exports_in_every_command() {
    let root = super::common::fixture_path(FIXTURE);
    let standalone = parse_analysis(&run_fallow_in_root(
        "health",
        &root,
        &["--format", "json", "--quiet"],
    ));
    let standalone = &standalone["vital_signs"];
    assert_eq!(standalone["counts"]["dead_exports"], 5);

    for extra in [&[][..], &["--show-cascade"][..]] {
        let mut cmd_args = vec![
            "--root",
            root.to_str().unwrap(),
            "--format",
            "json",
            "--quiet",
        ];
        cmd_args.extend_from_slice(extra);
        let combined = parse_analysis(&super::common::run_fallow_raw(&cmd_args));
        let combined = &combined["health"]["vital_signs"];
        assert_eq!(
            combined["dead_export_pct"], standalone["dead_export_pct"],
            "{extra:?}"
        );
        assert_eq!(
            combined["counts"]["dead_exports"], standalone["counts"]["dead_exports"],
            "{extra:?}"
        );
    }
}

/// A rule filter without unused files removes the file from the
/// report, so the findings in it must stay.
#[test]
fn rule_filter_without_unused_files_hides_nothing() {
    let root = super::common::fixture_path(FIXTURE);
    let full = dead_code_json(&root, &["--show-cascade"]);

    for (rule, key) in [
        ("unused-export", "unused_exports"),
        ("unused-type", "unused_types"),
    ] {
        let json = dead_code_json(&root, &["--only-rules", rule]);
        assert_eq!(json[key], full[key], "{rule}");
        assert!(paths(&json, key).contains(&DEAD_FILE.to_owned()), "{rule}");
        assert!(json.get("cascade_hidden").is_none(), "{rule}");
        assert_counts_agree(&json);
    }

    let json = dead_code_json(
        &root,
        &["--only-rules=unused-file", "--only-rules=unused-export"],
    );
    assert!(paths(&json, "unused_files").contains(&DEAD_FILE.to_owned()));
    assert!(!paths(&json, "unused_exports").contains(&DEAD_FILE.to_owned()));
    assert_eq!(json["cascade_hidden"], 3);
}

/// A changed-since scope that leaves the unused file out of the report hides
/// nothing: the scope already removed the findings of that file.
#[test]
fn changed_since_scope_without_the_unused_file_hides_nothing() {
    let dir = copy_fixture(FIXTURE);
    let root = dir.path();
    super::common::git(root, &["init", "-q", "-b", "main"]);
    super::common::commit_all(root, "base");
    std::fs::write(
        root.join("src/used.ts"),
        "export const used = 1;\nexport const liveUnused = 2;\nexport const added = 3;\n",
    )
    .unwrap();
    super::common::commit_all(root, "change");

    for extra in [&[][..], &["--only-rules=unused-export"][..]] {
        let mut args = vec!["--changed-since", "HEAD~1"];
        args.extend_from_slice(extra);
        let json = dead_code_json(root, &args);

        assert!(!paths(&json, "unused_files").contains(&DEAD_FILE.to_owned()));
        assert_eq!(cascade_paths(&json), Vec::<String>::new(), "{extra:?}");
        assert!(json.get("cascade_hidden").is_none(), "{extra:?}");
        assert_counts_agree(&json);
    }
}

/// The grouped envelope carries the count at its root, as the flat envelope
/// does, and no group carries it.
#[test]
fn grouped_output_carries_the_hidden_count_at_the_root() {
    let dir = copy_fixture(FIXTURE);
    std::fs::write(dir.path().join("CODEOWNERS"), "[Core]\n* @team\n").unwrap();
    let flat = dead_code_json(dir.path(), &[]);

    for mode in ["directory", "owner", "section"] {
        let json = dead_code_json(dir.path(), &["--group-by", mode]);
        assert_eq!(json["cascade_hidden"], flat["cascade_hidden"], "{mode}");
        assert_eq!(json["total_findings"], flat["total_findings"], "{mode}");
        for group in json["groups"].as_array().unwrap() {
            assert!(group.get("cascade_hidden").is_none(), "{mode}: {group}");
        }
    }

    let shown = dead_code_json(dir.path(), &["--group-by", "directory", "--show-cascade"]);
    assert!(shown.get("cascade_hidden").is_none());
}

/// Grouped markdown has no entry for a hidden finding either, so the report
/// names the count once, outside the groups.
#[test]
fn grouped_markdown_names_the_hidden_count_once() {
    let root = super::common::fixture_path(FIXTURE);
    let markdown = |extra: &[&str]| -> String {
        let mut args = vec!["--group-by", "directory", "--format", "markdown", "--quiet"];
        args.extend_from_slice(extra);
        run_fallow_in_root("dead-code", &root, &args).stdout
    };
    let note = "_4 findings in unused files are hidden; use `--show-cascade` to list them._";

    let grouped = markdown(&[]);
    assert_eq!(grouped.matches(note).count(), 1, "{grouped}");
    assert!(!markdown(&["--show-cascade"]).contains("--show-cascade"));
}

/// Save a health snapshot in a copy of the fixture and return its vital signs.
fn saved_vital_signs(extra: &[&str]) -> serde_json::Value {
    let dir = copy_fixture(FIXTURE);
    let mut args = vec!["--save-snapshot", "--format", "json", "--quiet"];
    args.extend_from_slice(extra);
    let output = run_fallow_in_root("health", dir.path(), &args);
    assert!(output.code == 0 || output.code == 1, "{}", output.stderr);
    let path = std::fs::read_dir(dir.path().join(".fallow/snapshots"))
        .expect("snapshot dir")
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .find(|path| path.extension().is_some_and(|ext| ext == "json"))
        .expect("snapshot json");
    let snapshot: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    snapshot["vital_signs"].clone()
}

/// A snapshot measures the code, so it counts the hidden findings and does
/// not change with `--show-cascade`.
#[test]
fn saved_snapshot_counts_hidden_findings_with_and_without_the_flag() {
    let hidden = saved_vital_signs(&[]);
    let shown = saved_vital_signs(&["--show-cascade"]);

    assert_eq!(hidden["counts"]["dead_exports"], 5, "{hidden}");
    assert_eq!(hidden["dead_export_pct"], shown["dead_export_pct"]);
    assert_eq!(hidden["counts"], shown["counts"]);
}

/// A trend against a snapshot saved without the flag shows no change in the
/// dead-export metric, with or without `--show-cascade`.
#[test]
fn trend_shows_no_dead_export_change_across_the_flag() {
    let dir = copy_fixture(FIXTURE);
    let save = run_fallow_in_root(
        "health",
        dir.path(),
        &["--save-snapshot", "--format", "json", "--quiet"],
    );
    assert!(save.code == 0 || save.code == 1, "{}", save.stderr);

    for extra in [&[][..], &["--show-cascade"][..]] {
        let mut args = vec!["--trend", "--format", "json", "--quiet"];
        args.extend_from_slice(extra);
        let trend = parse_analysis(&run_fallow_in_root("health", dir.path(), &args));
        let metric = trend["health_trend"]["metrics"]
            .as_array()
            .expect("trend metrics")
            .iter()
            .find(|metric| metric["name"] == "dead_export_pct")
            .cloned()
            .unwrap_or_else(|| panic!("{extra:?}: no dead_export_pct in {trend}"));
        assert_eq!(metric["previous"], metric["current"], "{extra:?}: {metric}");
        assert_eq!(metric["delta"], 0.0, "{extra:?}: {metric}");
    }
}

/// A `fallow-core` test can leave a `node_modules` link to a workspace
/// package in a shared fixture, so the copy must leave symlinks out.
#[cfg(unix)]
#[test]
fn fixture_copy_skips_a_symlink_to_a_folder() {
    let source = tempfile::tempdir().expect("source dir");
    let package = source.path().join("packages/core");
    std::fs::create_dir_all(&package).expect("package dir");
    std::fs::write(package.join("index.ts"), "export {};\n").expect("source file");
    std::fs::create_dir_all(source.path().join("node_modules")).expect("node_modules dir");
    std::os::unix::fs::symlink(&package, source.path().join("node_modules/core"))
        .expect("package link");

    let target = tempfile::tempdir().expect("target dir");
    super::common::copy_fixture_tree(source.path(), target.path());

    assert!(target.path().join("packages/core/index.ts").is_file());
    assert!(!target.path().join("node_modules/core").exists());
}

/// Tests on the shared fixture write `.fallow` cache files while other tests
/// copy that fixture, so the copy must leave the cache out.
#[test]
fn fixture_copy_skips_the_fallow_cache() {
    let source = tempfile::tempdir().expect("source dir");
    std::fs::create_dir_all(source.path().join(".fallow/cache")).expect("cache dir");
    std::fs::write(source.path().join(".fallow/cache/entry.bin"), b"x").expect("cache file");
    std::fs::create_dir_all(source.path().join("src")).expect("src dir");
    std::fs::write(source.path().join("src/index.ts"), "export {};\n").expect("source file");

    let target = tempfile::tempdir().expect("target dir");
    super::common::copy_fixture_tree(source.path(), target.path());

    assert!(target.path().join("src/index.ts").is_file());
    assert!(!target.path().join(".fallow").exists());
}

/// Regression test for issue #6161: namespace-escapes findings inside an
/// unused file are cascade-hidden by default, visible with `--show-cascade` or
/// `--only-rules namespace-escape`, and stay fresh in a saved baseline.
#[test]
fn namespace_escapes_in_unused_files_are_cascade_hidden() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    std::fs::create_dir_all(root.join("src")).expect("src dir");
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"repro","private":true,"type":"module"}"#,
    )
    .expect("package.json");
    std::fs::write(
        root.join(".fallowrc.json"),
        r#"{"entry":["src/entry.ts"],"rules":{"unused-file":"error","namespace-escape":"error"}}"#,
    )
    .expect(".fallowrc.json");
    std::fs::write(
        root.join("src/entry.ts"),
        "import { a } from './lib.ts';\nconsole.log(a);\n",
    )
    .expect("entry.ts");
    std::fs::write(
        root.join("src/lib.ts"),
        "export const a = 1;\nexport const b = 2;\n",
    )
    .expect("lib.ts");
    std::fs::write(
        root.join("src/deadCatalog.ts"),
        "import * as lib from './lib.ts';\nexport const catalog = { lib };\n",
    )
    .expect("deadCatalog.ts");

    // Default run hides namespace-escapes inside the unused file.
    let hidden = dead_code_json(root, &["--no-cache"]);
    assert_eq!(
        paths(&hidden, "unused_files"),
        vec!["src/deadCatalog.ts".to_owned()]
    );
    assert!(
        hidden["namespace_escapes"]
            .as_array()
            .expect("escapes")
            .is_empty()
    );
    assert!(hidden["summary"].get("namespace_escapes").is_none());
    assert_eq!(hidden["cascade_hidden"], 1);
    assert_counts_agree(&hidden);

    // `--show-cascade` restores the namespace escape.
    let shown = dead_code_json(root, &["--no-cache", "--show-cascade"]);
    assert_eq!(
        paths(&shown, "namespace_escapes"),
        vec!["src/deadCatalog.ts".to_owned()]
    );
    assert!(shown.get("cascade_hidden").is_none());
    assert_counts_agree(&shown);

    // `--only-rules namespace-escape` omits unused files, so the escape stays visible.
    let escapes_only = dead_code_json(root, &["--no-cache", "--only-rules=namespace-escape"]);
    assert_eq!(
        paths(&escapes_only, "namespace_escapes"),
        vec!["src/deadCatalog.ts".to_owned()]
    );
    assert!(escapes_only.get("cascade_hidden").is_none());
    assert_counts_agree(&escapes_only);

    // A baseline saved with `--show-cascade` stays fresh when cascade hides the escape.
    let baseline = root.join("baseline.json");
    let baseline_str = baseline.to_str().unwrap();
    let saved = run_fallow_in_root(
        "dead-code",
        root,
        &json_args(&[
            "--no-cache",
            "--show-cascade",
            "--save-baseline",
            baseline_str,
        ]),
    );
    assert!(saved.code == 0 || saved.code == 1, "{}", saved.stderr);
    let saved_baseline: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&baseline).expect("read baseline"))
            .expect("baseline json");
    assert_eq!(
        saved_baseline["dead_code"]["namespace_escapes"]
            .as_array()
            .expect("namespace_escapes array")
            .len(),
        1
    );

    let checked = run_fallow_in_root(
        "dead-code",
        root,
        &json_args(&[
            "--no-cache",
            "--baseline",
            baseline_str,
            "--fail-on-stale-baseline",
        ]),
    );
    assert_eq!(checked.code, 0, "stderr: {}", checked.stderr);
    let checked_json = parse_analysis(&checked);
    assert_eq!(checked_json["baseline_staleness"]["baseline_entries"], 2);
    assert_eq!(checked_json["baseline_staleness"]["matched_entries"], 2);
    assert_eq!(checked_json["baseline_staleness"]["stale_entries"], 0);
    assert_eq!(checked_json["baseline_staleness"]["gate_trips"], false);
    assert_eq!(checked_json["total_findings"], 0);
}
