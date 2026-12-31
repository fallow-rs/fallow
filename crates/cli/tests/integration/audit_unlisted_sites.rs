//! Multiple callers share one finding for a package or executable.
#![allow(clippy::unwrap_used, reason = "fixture setup")]

use crate::common::{
    commit_all, git, git_capture, parse_analysis, parse_json, run_fallow_raw_in_dir,
};
use std::fs;
use std::path::Path;

const UNLISTED_SITE: &str = "import pad from 'left-pad';\nimport {execSync} from 'node:child_process';\nconsole.log(pad('a',2),execSync('ghost-lint --check'));\n";

fn setup_sites_repo(dir: &Path, files: &[(&str, &str)]) {
    fs::create_dir(dir.join("src")).unwrap();
    fs::create_dir(dir.join("node_modules")).unwrap();
    fs::write(dir.join("node_modules/.keep"), "").unwrap();
    fs::write(
        dir.join("package.json"),
        r#"{"name":"sites","main":"src/index.ts","private":true}"#,
    )
    .unwrap();
    fs::write(
        dir.join(".fallowrc.json"),
        r#"{"rules":{"unlisted-binary":"error"}}"#,
    )
    .unwrap();
    let index = files
        .iter()
        .map(|(name, _)| format!("import './{name}';"))
        .collect::<Vec<_>>()
        .join(" ");
    fs::write(dir.join("src/index.ts"), format!("{index}\n")).unwrap();
    for (name, content) in files {
        fs::write(dir.join(format!("src/{name}.ts")), content).unwrap();
    }
    git(dir, &["init", "-b", "main"]);
    commit_all(dir, "old uses");
}

#[test]
fn editing_an_old_site_does_not_hide_a_new_import_or_binary_use() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    setup_sites_repo(dir, &[("a", UNLISTED_SITE), ("b", "console.log(2);\n")]);
    git(dir, &["checkout", "-b", "feature"]);
    fs::write(
        dir.join("src/a.ts"),
        format!("console.log(1);\n{UNLISTED_SITE}"),
    )
    .unwrap();
    commit_all(dir, "shift the old sites");
    let run = || {
        run_fallow_raw_in_dir(
            dir,
            &["audit", "--base", "main", "--format", "json", "--quiet"],
        )
    };
    assert_eq!(run().code, 0);
    fs::rename(dir.join("src/a.ts"), dir.join("src/renamed.ts")).unwrap();
    fs::write(
        dir.join("src/index.ts"),
        "import './renamed'; import './b';\n",
    )
    .unwrap();
    commit_all(dir, "rename the original caller");
    let renamed = run();
    let json = parse_analysis(&renamed);
    assert_eq!(renamed.code, 0, "{json}");
    for key in ["unlisted_dependencies", "unlisted_binaries"] {
        assert_eq!(json["dead_code"][key][0]["introduced"], false, "{json}");
    }
    fs::write(dir.join("src/b.ts"), UNLISTED_SITE).unwrap();
    commit_all(dir, "new uses");
    for _ in 0..2 {
        let output = run();
        let json = parse_analysis(&output);
        assert_eq!(output.code, 1, "{json}");
        for key in ["unlisted_dependencies", "unlisted_binaries"] {
            assert_eq!(json["dead_code"][key][0]["introduced"], true, "{json}");
        }
    }
}

#[test]
fn a_new_script_in_the_same_manifest_introduces_the_binary() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::create_dir(dir.join("node_modules")).unwrap();
    fs::write(dir.join("node_modules/.keep"), "").unwrap();
    fs::write(dir.join("index.ts"), "console.log(1);\n").unwrap();
    fs::write(
        dir.join(".fallowrc.json"),
        r#"{"rules":{"unlisted-binary":"error"}}"#,
    )
    .unwrap();
    let manifest = dir.join("package.json");
    let mut pkg =
        serde_json::json!({"name":"scripts","main":"index.ts","scripts":{"lint":"ghost-lint"}});
    fs::write(&manifest, pkg.to_string()).unwrap();
    git(dir, &["init", "-b", "main"]);
    commit_all(dir, "base");
    git(dir, &["checkout", "-b", "feature"]);
    pkg["scripts"]["check"] = "ghost-lint --check".into();
    fs::write(&manifest, pkg.to_string()).unwrap();
    commit_all(dir, "add another script");
    let output = run_fallow_raw_in_dir(
        dir,
        &["audit", "--base", "main", "--format", "json", "--quiet"],
    );
    let json = parse_analysis(&output);
    assert_eq!(
        json["dead_code"]["unlisted_binaries"][0]["introduced"], true,
        "{json}"
    );
}

#[test]
fn net_zero_move_between_kept_files_stays_inherited() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    setup_sites_repo(dir, &[("a", UNLISTED_SITE), ("b", "console.log(2);\n")]);
    git(dir, &["checkout", "-b", "feature"]);
    fs::write(dir.join("src/a.ts"), "console.log(1);\n").unwrap();
    fs::write(dir.join("src/b.ts"), UNLISTED_SITE).unwrap();
    commit_all(dir, "move uses from a to b");

    let output = run_fallow_raw_in_dir(
        dir,
        &["audit", "--base", "main", "--format", "json", "--quiet"],
    );
    let json = parse_analysis(&output);
    assert_eq!(output.code, 0, "{json}");
    for key in ["unlisted_dependencies", "unlisted_binaries"] {
        assert_eq!(json["dead_code"][key][0]["introduced"], false, "{json}");
    }
}

#[test]
fn net_zero_package_script_rename_stays_inherited() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::create_dir(dir.join("node_modules")).unwrap();
    fs::write(dir.join("node_modules/.keep"), "").unwrap();
    fs::write(dir.join("index.ts"), "console.log(1);\n").unwrap();
    fs::write(
        dir.join(".fallowrc.json"),
        r#"{"rules":{"unlisted-binary":"error"}}"#,
    )
    .unwrap();
    let manifest = dir.join("package.json");
    fs::write(
        &manifest,
        serde_json::json!({"name":"scripts","main":"index.ts","scripts":{"lint":"ghost-lint"}})
            .to_string(),
    )
    .unwrap();
    git(dir, &["init", "-b", "main"]);
    commit_all(dir, "base");
    git(dir, &["checkout", "-b", "feature"]);
    fs::write(
        &manifest,
        serde_json::json!({"name":"scripts","main":"index.ts","scripts":{"lint:js":"ghost-lint"}})
            .to_string(),
    )
    .unwrap();
    commit_all(dir, "rename script");

    let output = run_fallow_raw_in_dir(
        dir,
        &["audit", "--base", "main", "--format", "json", "--quiet"],
    );
    let json = parse_analysis(&output);
    assert_eq!(output.code, 0, "{json}");
    assert_eq!(
        json["dead_code"]["unlisted_binaries"][0]["introduced"], false,
        "{json}"
    );
}

#[test]
fn move_plus_extra_caller_is_introduced() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    setup_sites_repo(
        dir,
        &[
            ("a", UNLISTED_SITE),
            ("b", "console.log(2);\n"),
            ("c", "console.log(3);\n"),
        ],
    );
    git(dir, &["checkout", "-b", "feature"]);
    fs::write(dir.join("src/a.ts"), "console.log(1);\n").unwrap();
    fs::write(dir.join("src/b.ts"), UNLISTED_SITE).unwrap();
    fs::write(dir.join("src/c.ts"), UNLISTED_SITE).unwrap();
    commit_all(dir, "move and add extra caller");

    let output = run_fallow_raw_in_dir(
        dir,
        &["audit", "--base", "main", "--format", "json", "--quiet"],
    );
    let json = parse_analysis(&output);
    assert_eq!(output.code, 1, "{json}");
    for key in ["unlisted_dependencies", "unlisted_binaries"] {
        assert_eq!(json["dead_code"][key][0]["introduced"], true, "{json}");
    }
}

#[test]
fn merged_main_caller_stays_inherited_while_branch_caller_is_introduced() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    setup_sites_repo(
        dir,
        &[
            ("a", UNLISTED_SITE),
            ("b", "console.log(2);\n"),
            ("c", "console.log(3);\n"),
        ],
    );
    let origin = dir.to_string_lossy().into_owned();
    git(dir, &["remote", "add", "origin", &origin]);

    git(dir, &["checkout", "-b", "feature"]);
    fs::write(
        dir.join("src/a.ts"),
        format!("console.log(1);\n{UNLISTED_SITE}"),
    )
    .unwrap();
    commit_all(dir, "feature base");
    git(
        dir,
        &["update-ref", "refs/remotes/origin/feature", "feature"],
    );
    git(dir, &["branch", "--set-upstream-to", "origin/feature"]);

    git(dir, &["checkout", "main"]);
    fs::write(dir.join("src/c.ts"), UNLISTED_SITE).unwrap();
    commit_all(dir, "main adds caller");
    git(dir, &["update-ref", "refs/remotes/origin/main", "main"]);

    git(dir, &["checkout", "feature"]);
    git(dir, &["merge", "--no-ff", "--no-edit", "origin/main"]);
    fs::write(
        dir.join("src/c.ts"),
        format!("console.log(4);\n{UNLISTED_SITE}"),
    )
    .unwrap();
    commit_all(dir, "edit merged main caller");

    let run =
        || run_fallow_raw_in_dir(dir, &["audit", "--format", "json", "--no-cache", "--quiet"]);
    let output = run();
    let json = parse_analysis(&output);
    assert_eq!(output.code, 0, "{json}");
    for key in ["unlisted_dependencies", "unlisted_binaries"] {
        assert_eq!(json["dead_code"][key][0]["introduced"], false, "{json}");
    }

    fs::write(dir.join("src/b.ts"), UNLISTED_SITE).unwrap();
    commit_all(dir, "feature adds caller");
    let output = run();
    let json = parse_analysis(&output);
    assert_eq!(output.code, 1, "{json}");
    for key in ["unlisted_dependencies", "unlisted_binaries"] {
        assert_eq!(json["dead_code"][key][0]["introduced"], true, "{json}");
    }
}

/// The audit counts the callers of the whole change, and the finding is new
/// only when a new caller is in the report scope.
#[test]
fn a_path_or_diff_scope_reports_only_its_own_new_callers() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    setup_sites_repo(
        dir,
        &[
            ("a", UNLISTED_SITE),
            ("b", "console.log(2);\n"),
            ("c", "console.log(3);\n"),
        ],
    );
    let introduced = |scope: &[&str]| {
        let args = [
            &["audit", "--base", "main", "--format", "json", "--quiet"],
            scope,
        ]
        .concat();
        let json = parse_analysis(&run_fallow_raw_in_dir(dir, &args));
        ["unlisted_dependencies", "unlisted_binaries"]
            .map(|key| json["dead_code"][key][0]["introduced"].clone())
    };

    git(dir, &["checkout", "-b", "split"]);
    fs::write(dir.join("src/a.ts"), "console.log(1);\n").unwrap();
    fs::write(dir.join("src/b.ts"), UNLISTED_SITE).unwrap();
    fs::write(dir.join("src/c.ts"), UNLISTED_SITE).unwrap();
    commit_all(dir, "move the uses from a to b and c");
    assert_eq!(introduced(&["src/b.ts"]), [true, true]);
    assert_eq!(introduced(&["src/c.ts"]), [true, true]);

    git(dir, &["checkout", "-b", "edit", "main"]);
    let edited = UNLISTED_SITE
        .replace("pad", "p")
        .replace("left-p", "left-pad")
        .replace("--check", "--fix");
    fs::write(dir.join("src/a.ts"), edited).unwrap();
    fs::write(dir.join("src/b.ts"), UNLISTED_SITE).unwrap();
    commit_all(dir, "edit the old caller and add a caller");
    let tmp = tempfile::tempdir().unwrap();
    let diff_of_old_caller = tmp.path().join("a.diff");
    fs::write(
        &diff_of_old_caller,
        git_capture(dir, &["diff", "main", "--", "src/a.ts"]),
    )
    .unwrap();
    assert_eq!(introduced(&[]), [true, true]);
    assert_eq!(introduced(&["src/a.ts"]), [false, false]);
    assert_eq!(
        introduced(&["--diff-file", diff_of_old_caller.to_str().unwrap()]),
        [false, false]
    );
}

#[test]
fn audit_leads_with_the_changed_caller_and_keeps_the_others() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    setup_sites_repo(dir, &[("a", UNLISTED_SITE), ("b", "console.log(2);\n")]);
    git(dir, &["checkout", "-b", "feature"]);
    fs::write(dir.join("src/b.ts"), UNLISTED_SITE).unwrap();
    commit_all(dir, "add a caller");

    for extra_args in [&[][..], &["src/b.ts"][..], &["src"][..]] {
        let mut args = vec!["audit", "--base", "main", "--format", "json", "--quiet"];
        args.extend_from_slice(extra_args);
        let output = run_fallow_raw_in_dir(dir, &args);
        let json = parse_json(&output);
        assert_eq!(output.code, 1, "{json}");
        let findings = json["dead_code"]["findings"].as_array().unwrap();
        for (rule, sites, line) in [
            ("unlisted-dependency", "imported_from", 1),
            ("unlisted-binary", "used_in", 3),
        ] {
            let finding = findings.iter().find(|f| f["rule"] == rule).unwrap();
            assert_eq!(
                finding["location"]["path"], "src/b.ts",
                "args={extra_args:?}: {finding}"
            );
            assert_eq!(finding["location"]["line"], line);
            assert_eq!(finding["details"]["introduced"], true);
            let callers = finding["details"][sites].as_array().unwrap();
            assert_eq!(callers.len(), 2);
            assert_eq!(callers[0]["path"], "src/b.ts");
            assert_eq!(callers[1]["path"], "src/a.ts");
        }
    }
}
