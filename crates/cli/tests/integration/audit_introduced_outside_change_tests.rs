//! `audit --gate new-only` reports each introduced finding, also when the
//! finding is not in a changed file.
//!
//! A change can remove the last use of a dependency, a class member, an enum
//! member or a type, and it can change the resolution of an import in another
//! file. `fallow dead-code` then fails on the default branch after the merge,
//! so the audit of the change must fail first. A finding outside the changed
//! files that the base also reported stays out of the report.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

use std::fs;
use std::path::Path;

use tempfile::TempDir;

use crate::common::{commit_all, git, git_capture, parse_json, run_fallow_raw_in_dir};

const CONFIG: &str = r#"{"entry": ["src/index.ts"], "rules": {"unused-class-member": "error", "unused-enum-member": "error", "unused-type": "error"}}"#;

const LIB: &str = "\
export enum Color { Red = \"r\", Green = \"g\", OldMember = \"o\" }
export class Box { size(): number { return 1; } grow(): number { return 2; } oldMethod(): number { return 3; } }
export type Shape = { a: number };
export type OldType = { b: number };
export const used = (): number => 1;
";

const BASE_INDEX: &str = "\
import kept from \"kept\";
import leftPad from \"left-pad\";
import { Box, Color, used, type Shape } from \"./lib\";
const shape: Shape = { a: 1 };
const box = new Box();
console.log(kept, leftPad, shape, box.size(), box.grow(), Color.Red, Color.Green, used());
";

const HEAD_INDEX: &str = "\
import kept from \"kept\";
import { Box, Color, used } from \"./lib\";
const box = new Box();
console.log(kept, box.size(), Color.Red, used());
";

const ORPHANED: [&str; 4] = [
    "unused-class-member src/lib.ts grow",
    "unused-dependency package.json left-pad",
    "unused-enum-member src/lib.ts Green",
    "unused-type src/lib.ts Shape",
];

/// The base has one unused symbol of each kind already: `old-dep`,
/// `OldMember`, `oldMethod` and `OldType`.
fn fixture() -> TempDir {
    let tmp = TempDir::new().expect("failed to create temp dir");
    let dir = tmp.path();
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(dir.join(".gitignore"), ".fallow\nnode_modules\n*.diff\n").unwrap();
    fs::write(
        dir.join("package.json"),
        r#"{"name": "app", "version": "1.0.0", "private": true, "dependencies": {"kept": "1.0.0", "left-pad": "1.0.0", "old-dep": "1.0.0"}}"#,
    )
    .unwrap();
    fs::write(dir.join(".fallowrc.json"), CONFIG).unwrap();
    fs::write(dir.join("src/index.ts"), BASE_INDEX).unwrap();
    fs::write(dir.join("src/lib.ts"), LIB).unwrap();
    git(dir, &["init", "-b", "main"]);
    git(dir, &["config", "core.autocrlf", "false"]);
    commit_all(dir, "baseline");
    git(dir, &["checkout", "-b", "head"]);
    tmp
}

fn drop_uses(dir: &Path) {
    fs::write(dir.join("src/index.ts"), HEAD_INDEX).unwrap();
    commit_all(dir, "drop uses");
}

struct Audit {
    code: i32,
    verdict: String,
    /// `<rule> <path> <symbol>` of each introduced dead-code finding.
    introduced: Vec<String>,
    /// The same label of each inherited dead-code finding in the report.
    inherited: Vec<String>,
}

fn symbol_of(finding: &serde_json::Value) -> String {
    [
        "member_name",
        "export_name",
        "package_name",
        "specifier",
        "entry_name",
    ]
    .into_iter()
    .find_map(|field| finding["details"][field].as_str())
    .unwrap_or_default()
    .to_owned()
}

fn audit(dir: &Path, extra: &[&str]) -> Audit {
    audit_against(dir, Some("main"), extra)
}

/// Audit against `base`, or against the detected base.
fn audit_against(dir: &Path, base: Option<&str>, extra: &[&str]) -> Audit {
    let mut args = vec![
        "audit",
        "--root",
        dir.to_str().unwrap(),
        "--format",
        "json",
        "--quiet",
        "--no-css",
    ];
    if let Some(base) = base {
        args.extend_from_slice(&["--base", base]);
    }
    args.extend_from_slice(extra);
    let output = run_fallow_raw_in_dir(dir, &args);
    assert!(
        output.code == 0 || output.code == 1,
        "audit failed. stdout: {}\nstderr: {}",
        output.stdout,
        output.stderr
    );
    let json = parse_json(&output);
    let (mut introduced, mut inherited) = (Vec::new(), Vec::new());
    for finding in json["dead_code"]["findings"]
        .as_array()
        .into_iter()
        .flatten()
    {
        let label = format!(
            "{} {} {}",
            finding["rule"].as_str().unwrap(),
            finding["location"]["path"]
                .as_str()
                .unwrap_or_default()
                .replace('\\', "/"),
            symbol_of(finding)
        );
        if finding["details"]["introduced"] == true {
            introduced.push(label);
        } else {
            inherited.push(label);
        }
    }
    introduced.sort();
    inherited.sort();
    Audit {
        code: output.code,
        verdict: json["verdict"].as_str().unwrap().to_owned(),
        introduced,
        inherited,
    }
}

fn assert_reports_only_the_orphans(result: &Audit) {
    assert_eq!(result.introduced, ORPHANED);
    assert_eq!(result.inherited, Vec::<String>::new());
    assert_eq!(result.verdict, "fail");
    assert_eq!(result.code, 1);
}

#[test]
fn removing_the_last_uses_reports_the_findings_in_the_untouched_files() {
    let tmp = fixture();
    drop_uses(tmp.path());

    let uncached = audit(tmp.path(), &["--no-cache"]);
    let cold = audit(tmp.path(), &[]);
    let warm = audit(tmp.path(), &[]);

    for result in [uncached, cold, warm] {
        assert_reports_only_the_orphans(&result);
    }
}

/// A new file makes the in-memory base ineligible, so this run compares with
/// a worktree of the base commit.
#[test]
fn a_base_worktree_reports_the_same_findings() {
    let tmp = fixture();
    fs::write(tmp.path().join("src/index.ts"), HEAD_INDEX).unwrap();
    fs::write(tmp.path().join("notes.config.ts"), "export default {};\n").unwrap();
    commit_all(tmp.path(), "drop uses and add a file");

    let result = audit(tmp.path(), &["--no-cache"]);

    for orphan in ORPHANED {
        assert!(
            result.introduced.iter().any(|label| label == orphan),
            "{orphan}: {:?}",
            result.introduced
        );
    }
    assert_eq!(result.inherited, Vec::<String>::new());
    assert_eq!(result.verdict, "fail");
}

/// CI integrations pass the diff of the pull request. The findings are not on
/// an added line of that diff.
#[test]
fn a_diff_file_does_not_hide_the_introduced_findings() {
    let tmp = fixture();
    drop_uses(tmp.path());
    let diff = tmp.path().join("pr.diff");
    fs::write(&diff, git_capture(tmp.path(), &["diff", "main...HEAD"])).unwrap();

    let result = audit(
        tmp.path(),
        &["--no-cache", "--diff-file", diff.to_str().unwrap()],
    );

    assert_reports_only_the_orphans(&result);
}

#[test]
fn old_findings_in_untouched_files_stay_out_of_the_report() {
    let tmp = fixture();
    fs::write(
        tmp.path().join("src/index.ts"),
        format!("{BASE_INDEX}console.log(\"edited\");\n"),
    )
    .unwrap();
    commit_all(tmp.path(), "edit the entry");

    for extra in [&["--no-cache"][..], &[], &["--no-cache", "--gate", "all"]] {
        let result = audit(tmp.path(), extra);
        assert_eq!(result.introduced, Vec::<String>::new(), "{extra:?}");
        assert_eq!(result.inherited, Vec::<String>::new(), "{extra:?}");
        assert_eq!(result.verdict, "pass", "{extra:?}");
    }
}

#[test]
fn a_scope_path_bounds_the_introduced_findings() {
    let tmp = fixture();
    drop_uses(tmp.path());
    let entry = tmp.path().join("src/index.ts");
    let sources = tmp.path().join("src");

    let only_entry = audit(tmp.path(), &["--no-cache", entry.to_str().unwrap()]);
    assert_eq!(only_entry.introduced, Vec::<String>::new());
    assert_eq!(only_entry.verdict, "pass");

    let only_sources = audit(tmp.path(), &["--no-cache", sources.to_str().unwrap()]);
    assert_eq!(
        only_sources.introduced,
        [ORPHANED[0], ORPHANED[2], ORPHANED[3]]
    );
}

/// The manifest changed and the importer did not.
#[test]
fn removing_a_dependency_reports_the_import_in_an_untouched_file() {
    let tmp = fixture();
    fs::write(
        tmp.path().join("package.json"),
        r#"{"name": "app", "version": "1.0.0", "private": true, "dependencies": {"kept": "1.0.0", "old-dep": "1.0.0"}}"#,
    )
    .unwrap();
    commit_all(tmp.path(), "remove left-pad");

    let result = audit(tmp.path(), &["--no-cache"]);

    assert_eq!(result.introduced.len(), 1, "{:?}", result.introduced);
    assert!(
        result.introduced[0].starts_with("unlisted-dependency")
            && result.introduced[0].ends_with("left-pad"),
        "{:?}",
        result.introduced
    );
    assert_eq!(result.verdict, "fail");
}

#[test]
fn deleting_a_file_reports_the_broken_import_in_an_untouched_file() {
    let tmp = fixture();
    let dir = tmp.path();
    git(dir, &["checkout", "main"]);
    fs::write(dir.join("src/extra.ts"), "export const extra = 1;\n").unwrap();
    fs::write(
        dir.join("src/index.ts"),
        format!("{BASE_INDEX}import {{ extra }} from \"./extra\";\nconsole.log(extra);\n"),
    )
    .unwrap();
    commit_all(dir, "add extra");
    git(dir, &["checkout", "-B", "head", "main"]);
    fs::remove_file(dir.join("src/extra.ts")).unwrap();
    commit_all(dir, "delete extra");

    let result = audit(dir, &["--no-cache"]);

    assert_eq!(
        result.introduced,
        ["unresolved-import src/index.ts ./extra"]
    );
    // The default severity of `unresolved-import` is `warn`.
    assert_eq!(result.verdict, "warn");
}

/// An old unused member moves with its file, so it is not introduced.
#[test]
fn renaming_a_file_does_not_introduce_its_old_findings() {
    let tmp = fixture();
    let dir = tmp.path();
    git(dir, &["mv", "src/lib.ts", "src/shapes.ts"]);
    fs::write(
        dir.join("src/index.ts"),
        BASE_INDEX.replace("./lib", "./shapes"),
    )
    .unwrap();
    commit_all(dir, "rename lib");

    let result = audit(dir, &["--no-cache"]);

    assert_eq!(result.introduced, Vec::<String>::new());
    assert_eq!(result.verdict, "pass");
}

/// The merged commit of the default branch orphaned the dependency, so the
/// change that merged it did not. The detected base is the upstream of the
/// branch, which does not have the merged commit.
#[test]
fn a_finding_that_the_default_branch_introduced_stays_inherited() {
    let tmp = fixture();
    let dir = tmp.path();
    let origin = dir.to_str().unwrap();
    git(dir, &["remote", "add", "origin", origin]);
    fs::write(dir.join("NOTES.md"), "notes\n").unwrap();
    commit_all(dir, "add notes");
    git(dir, &["update-ref", "refs/remotes/origin/topic", "head"]);
    git(dir, &["branch", "--set-upstream-to", "origin/topic"]);
    let fork = git_capture(dir, &["rev-parse", "head"]);
    git(dir, &["checkout", "main"]);
    drop_uses(dir);
    git(dir, &["update-ref", "refs/remotes/origin/main", "main"]);
    git(dir, &["checkout", "head"]);
    git(dir, &["merge", "--no-ff", "--no-edit", "origin/main"]);

    let detected = audit_against(dir, None, &["--no-cache"]);
    let against_fork = audit_against(dir, Some(fork.trim()), &["--no-cache"]);

    assert_eq!(detected.introduced, Vec::<String>::new());
    assert_eq!(detected.verdict, "pass");
    assert_eq!(against_fork.introduced, ORPHANED);
}

/// The style check reads the unused exports of the dead-code pass. With a
/// diff, an old unused style export outside the diff stays out of the report.
#[test]
fn a_diff_file_hides_an_old_unused_style_export() {
    let tmp = fixture();
    let dir = tmp.path();
    git(dir, &["checkout", "main"]);
    fs::write(
        dir.join("src/ui.ts"),
        "import styled from \"styled-components\";\nexport const Used = styled.div`color: red;`;\nexport const Dead = styled.div`color: blue;`;\n",
    )
    .unwrap();
    fs::write(
        dir.join("src/index.ts"),
        format!("{BASE_INDEX}import {{ Used }} from \"./ui\";\nconsole.log(Used);\n"),
    )
    .unwrap();
    commit_all(dir, "add styles");
    git(dir, &["checkout", "-B", "head", "main"]);
    let index = fs::read_to_string(dir.join("src/index.ts")).unwrap();
    fs::write(
        dir.join("src/index.ts"),
        format!("{index}console.log(\"more\");\n"),
    )
    .unwrap();
    commit_all(dir, "log more");
    let diff = dir.join("change.diff");
    fs::write(&diff, git_capture(dir, &["diff", "main...HEAD"])).unwrap();

    let style_findings = |extra: &[&str]| {
        let mut args = vec![
            "audit",
            "--root",
            dir.to_str().unwrap(),
            "--base",
            "main",
            "--format",
            "json",
            "--quiet",
            "--no-cache",
        ];
        args.extend_from_slice(extra);
        let json = parse_json(&run_fallow_raw_in_dir(dir, &args));
        json["health"]["findings"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|finding| finding["rule"] == "css-dead-surface")
            .count()
    };

    assert_eq!(style_findings(&[]), 1);
    assert_eq!(style_findings(&["--diff-file", diff.to_str().unwrap()]), 0);
}
