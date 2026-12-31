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
    stderr: String,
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
        if finding["details"]["introduced"]
            .as_bool()
            .expect("each finding has an introduced flag")
        {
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
        stderr: output.stderr,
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

    // A diff that only deletes a file still states a change.
    fs::write(dir.join("pr.diff"), git_capture(dir, &["diff", "main"])).unwrap();
    assert_eq!(
        audit(dir, &["--diff-file", "pr.diff"]).introduced,
        result.introduced
    );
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
    assert_eq!(
        result.inherited,
        [
            "unused-class-member src/shapes.ts oldMethod",
            "unused-enum-member src/shapes.ts OldMember",
            "unused-type src/shapes.ts OldType",
        ]
    );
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

/// A repository with `base` on `main` and `head` as one commit on a branch.
/// `moves` runs before `head` is written. The diff of the branch is in
/// `pr.diff`.
fn change(base: &[(&str, &str)], moves: &[(&str, &str)], head: &[(&str, &str)]) -> TempDir {
    let tmp = TempDir::new().expect("failed to create temp dir");
    let dir = tmp.path();
    let write = |files: &[(&str, &str)]| {
        for (path, content) in files {
            let path = dir.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, content).unwrap();
        }
    };
    write(&[
        (".gitignore", ".fallow\n*.diff\n"),
        ("package.json", r#"{"name": "app", "private": true}"#),
    ]);
    write(base);
    git(dir, &["init", "-b", "main"]);
    git(dir, &["config", "core.autocrlf", "false"]);
    commit_all(dir, "baseline");
    git(dir, &["checkout", "-b", "head"]);
    for (from, to) in moves {
        git(dir, &["mv", from, to]);
    }
    write(head);
    commit_all(dir, "change");
    fs::write(dir.join("pr.diff"), git_capture(dir, &["diff", "main"])).unwrap();
    tmp
}

const TYPE_RULE: &str = r#"{"entry": ["src/index.ts"], "rules": {"unused-type": "error"}}"#;
const USES_LIB: &str = "import { used } from \"./lib\";\nconsole.log(used);\n";
const LIB_WITH_TYPE: &str = "export const used = 1;\nexport type Shape = { a: number };\n";

/// Git reports the rename of a root file, and an old unused type has the name
/// of that file. Only the paths in the base keys move.
#[test]
fn renaming_a_root_file_does_not_introduce_a_symbol_of_the_same_name() {
    let tmp = change(
        &[
            (".fallowrc.json", TYPE_RULE),
            ("src/index.ts", USES_LIB),
            ("src/lib.ts", LIB_WITH_TYPE),
            ("Shape", "some\ntext\n"),
        ],
        &[("Shape", "NOTES")],
        &[],
    );

    let result = audit(tmp.path(), &[]);

    assert_eq!((result.code, result.introduced), (0, Vec::new()));
}

fn duplicate_locations(dir: &Path) -> Vec<(bool, usize)> {
    let output = run_fallow_raw_in_dir(
        dir,
        &["audit", "--base", "main", "--format", "json", "--quiet"],
    );
    parse_json(&output)["dead_code"]["findings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|finding| finding["rule"] == "duplicate-export")
        .map(|finding| {
            (
                finding["details"]["introduced"].as_bool().unwrap(),
                finding["details"]["locations"].as_array().unwrap().len(),
            )
        })
        .collect()
}

/// The origin of a duplicate export depends on all its files. A duplicate that
/// got a file is introduced and names each file. One that lost a file is not.
#[test]
fn a_duplicate_export_compares_all_its_files() {
    const RULES: &str = r#"{"entry": ["src/index.ts"], "rules": {"duplicate-export": "error", "unused-export": "off"}}"#;
    const TWO: &str = "import \"./a\";\nimport \"./b\";\n";
    const THREE: &str = "import \"./a\";\nimport \"./b\";\nimport \"./c\";\n";
    const OLD: &str = "export const shared = 1;\n";
    const EDITED: &str = "export const shared = 2;\n";
    let files = |index| {
        [
            (".fallowrc.json", RULES),
            ("src/index.ts", index),
            ("src/a.ts", OLD),
            ("src/b.ts", OLD),
            ("src/c.ts", OLD),
        ]
    };

    let grown = change(
        &files(TWO),
        &[],
        &[
            ("src/index.ts", THREE),
            ("src/a.ts", EDITED),
            ("src/b.ts", EDITED),
        ],
    );
    assert_eq!(duplicate_locations(grown.path()), [(true, 3)]);

    let shrunk = change(
        &files(THREE),
        &[],
        &[
            ("src/a.ts", "console.log(1);\n"),
            ("src/b.ts", EDITED),
            ("src/c.ts", EDITED),
        ],
    );
    assert_eq!(duplicate_locations(shrunk.path()), [(false, 2)]);
}

/// Issue #7963: without its entry, the file reports the type that no module
/// uses, so the config edit introduced the finding. A rule that the config edit
/// turns on only shows an old finding.
#[test]
fn removing_an_entry_introduces_the_unused_type_and_enabling_a_rule_does_not() {
    const TWO_ENTRIES: &str =
        r#"{"entry": ["src/index.ts", "src/lib.ts"], "rules": {"unused-type": "error"}}"#;
    const RULE_OFF: &str = r#"{"entry": ["src/index.ts"], "rules": {"unused-type": "off"}}"#;
    let edit_config = |base| {
        change(
            &[
                (".fallowrc.json", base),
                ("src/index.ts", USES_LIB),
                ("src/lib.ts", LIB_WITH_TYPE),
            ],
            &[],
            &[(".fallowrc.json", TYPE_RULE)],
        )
    };

    let removed_entry = edit_config(TWO_ENTRIES);
    assert_eq!(
        audit(removed_entry.path(), &[]).introduced,
        ["unused-type src/lib.ts Shape"]
    );

    let enabled_rule = edit_config(RULE_OFF);
    assert_eq!(
        audit(enabled_rule.path(), &[]).introduced,
        Vec::<String>::new()
    );
}

/// An option that only decides what a report shows can change together with an
/// entry point. It does not hide the finding that the removed entry point
/// introduced, and alone it introduces nothing.
#[test]
fn a_report_option_does_not_change_which_code_was_in_use() {
    const LIB: &str = "\
import { Schema } from \"effect\";
export const User = Schema.Struct({ name: Schema.String });
export class Box { size(): number { return 1; } grow(): number { return 2; } }
export type Shape = { a: number };
/** @public */
export type Kept = { b: number };
";
    const INDEX: &str = "import { Box } from \"./lib\";\nconsole.log(new Box().size());\n";
    let config = |entries: &str, options: &str| {
        format!(
            r#"{{"entry": [{entries}], "rules": {{"unused-type": "error", "unused-class-member": "error", "unused-export": "off"}}{options}}}"#
        )
    };
    let edit = |base: &str, head: &str| {
        let tmp = change(
            &[
                (".fallowrc.json", base),
                ("src/index.ts", INDEX),
                ("src/lib.ts", LIB),
            ],
            &[],
            &[(".fallowrc.json", head)],
        );
        audit(tmp.path(), &["--no-cache"]).introduced
    };
    let both = r#""src/index.ts", "src/lib.ts""#;
    let one = r#""src/index.ts""#;
    let introduced = [
        "unused-class-member src/lib.ts grow",
        "unused-type src/lib.ts Shape",
    ];

    for (base_option, head_option) in [
        ("", ""),
        ("", r#", "usedClassMembers": ["size"]"#),
        (r#", "ignoreExportsUsedInFile": true"#, ""),
    ] {
        assert_eq!(
            edit(&config(both, base_option), &config(one, head_option)),
            introduced,
            "{base_option} {head_option}"
        );
    }
    for head_option in [
        r#", "keepExportTags": []"#,
        r#", "effect": {"schemaExportsAsTypes": true}"#,
    ] {
        assert_eq!(
            edit(&config(one, ""), &config(one, head_option)),
            Vec::<String>::new(),
            "{head_option}"
        );
    }
}

/// The change removes `src/lib.ts` from the entry points. The edit can be in a
/// file that the config extends, also above the audit root, and it can be the
/// deletion of the config file.
#[test]
fn each_config_file_that_removes_an_entry_introduces_the_unused_type() {
    const BOTH: &str = r#"{"entry": ["src/index.ts", "src/lib.ts"]}"#;
    const ONE: &str = r#"{"entry": ["src/index.ts"]}"#;
    let shape = ["unused-type src/lib.ts Shape"];
    let run = |dir: &str, base: &[(&str, &str)], deleted: &[&str], head: &[_], extra: &[&str]| {
        let (index, lib) = (format!("{dir}src/index.ts"), format!("{dir}src/lib.ts"));
        let mut files = vec![(index.as_str(), USES_LIB), (&lib, LIB_WITH_TYPE)];
        files.extend_from_slice(base);
        let tmp = change(&files, &[], head);
        for path in deleted {
            fs::remove_file(tmp.path().join(path)).unwrap();
        }
        audit(&tmp.path().join(dir), extra).introduced
    };
    let introduced =
        |dir: &str, base: &[_], deleted: &[&str], head: &[_]| run(dir, base, deleted, head, &[]);

    let extends = (".fallowrc.json", r#"{"extends": ["./base.json"]}"#);
    assert_eq!(
        introduced(
            "",
            &[extends, ("base.json", BOTH)],
            &[],
            &[("base.json", ONE)]
        ),
        shape,
        "extended file"
    );
    let nested = [
        ("app/package.json", r#"{"name": "nested", "private": true}"#),
        ("app/.fallowrc.json", r#"{"extends": ["../base.json"]}"#),
        ("base.json", BOTH),
    ];
    assert_eq!(
        introduced("app/", &nested, &[], &[("base.json", ONE)]),
        shape,
        "extended file above the root"
    );
    let above = r#"{"entry": ["app/src/index.ts", "app/src/lib.ts"]}"#;
    let explicit = [nested[0], ("policy.json", above)];
    assert_eq!(
        run(
            "app/",
            &explicit,
            &[],
            &[("policy.json", r#"{"entry": ["app/src/index.ts"]}"#)],
            &["--config", "../policy.json"]
        ),
        shape,
        "explicit file above the root"
    );
    // The globs of the copy are relative to `app/`, so `app/src/lib.ts` selects
    // no file.
    let parent = r#"{"entry": ["**/index.ts", "app/src/lib.ts"]}"#;
    assert_eq!(
        introduced(
            "app/",
            &[nested[0], (".fallowrc.json", parent)],
            &[],
            &[("app/.fallowrc.json", parent)]
        ),
        shape,
        "copy of the file in another folder"
    );
    let (deleted, notes) = ([".fallowrc.json"], [("notes.md", "No config.\n")]);
    let fallback = ("fallow.toml", "entry = [\"src/index.ts\"]\n");
    assert_eq!(
        introduced("", &[(".fallowrc.json", BOTH), fallback], &deleted, &notes),
        shape,
        "deleted file"
    );
    let rules = (".fallowrc.json", r#"{"rules": {"unused-type": "off"}}"#);
    assert_eq!(
        introduced("", &[rules], &deleted, &notes),
        Vec::<String>::new(),
        "deleted file without entries"
    );
}

/// After the config edit, only a test uses the export and the dependency.
#[test]
fn a_config_edit_introduces_the_test_only_findings() {
    let config = |entries: &str, ignored: &str| {
        format!(
            r#"{{"entry": [{entries}], "ignorePatterns": [{ignored}], "rules": {{"test-only-export": "error", "test-only-dependency": "error"}}}}"#
        )
    };
    let tmp = change(
        &[
            (
                ".fallowrc.json",
                &config(r#""src/index.ts", "src/lib.ts", "src/main.ts""#, ""),
            ),
            (
                "package.json",
                r#"{"name": "app", "private": true, "dependencies": {"left-pad": "1.0.0"}, "devDependencies": {"vitest": "1.0.0"}}"#,
            ),
            ("src/index.ts", USES_LIB),
            (
                "src/lib.ts",
                "export const used = 1;\nexport const helper = 2;\n",
            ),
            (
                "src/main.ts",
                "import leftPad from \"left-pad\";\nconsole.log(leftPad);\n",
            ),
            (
                "src/lib.test.ts",
                "import leftPad from \"left-pad\";\nimport { test } from \"vitest\";\nimport { helper } from \"./lib\";\ntest(\"helper\", () => { leftPad(helper); });\n",
            ),
        ],
        &[],
        &[(
            ".fallowrc.json",
            &config(r#""src/index.ts""#, r#""src/main.ts""#),
        )],
    );

    let introduced = audit(tmp.path(), &[]).introduced;

    for finding in [
        "test-only-dependency package.json left-pad",
        "test-only-export src/lib.ts helper",
    ] {
        assert!(
            introduced.iter().any(|label| label == finding),
            "{finding}: {introduced:?}"
        );
    }
}

/// `src/beta.ts` was an entry point, so its export was no duplicate. The new
/// entry point makes the only use of the dev dependency a production use.
#[test]
fn a_config_edit_introduces_the_duplicate_export_and_the_dev_dependency() {
    let config = |entry: &str| {
        format!(
            r#"{{"entry": ["src/index.ts", "{entry}"], "rules": {{"duplicate-export": "error", "dev-dependency-in-production": "error"}}}}"#
        )
    };
    let tmp = change(
        &[
            (".fallowrc.json", &config("src/beta.ts")),
            (
                "package.json",
                r#"{"name": "app", "private": true, "devDependencies": {"kleur": "4.0.0", "vitest": "1.0.0"}}"#,
            ),
            (
                "src/index.ts",
                "import { size as a } from \"./alpha\";\nimport { size as b } from \"./beta\";\nconsole.log(a, b);\n",
            ),
            ("src/alpha.ts", "export const size = 1;\n"),
            ("src/beta.ts", "export const size = 2;\n"),
            (
                "src/service.ts",
                "import kleur from \"kleur\";\nexport const hello = () => console.log(kleur.red(\"hi\"));\n",
            ),
            (
                "src/service.test.ts",
                "import { test } from \"vitest\";\nimport { hello } from \"./service\";\ntest(\"hello\", () => hello());\n",
            ),
        ],
        &[],
        &[(".fallowrc.json", &config("src/service.ts"))],
    );

    assert_eq!(
        audit(tmp.path(), &[]).introduced,
        [
            "dev-dependency-in-production package.json kleur",
            "duplicate-export src/alpha.ts size"
        ]
    );
}

/// `src/alpha.ts` becomes an entry point, so the duplicate loses a file. The
/// other two files had the same duplicate before.
#[test]
fn a_config_edit_that_shrinks_a_duplicate_export_introduces_nothing() {
    let config = |entries: &str| {
        format!(r#"{{"entry": [{entries}], "rules": {{"duplicate-export": "error"}}}}"#)
    };
    let tmp = change(
        &[
            (".fallowrc.json", &config(r#""src/index.ts""#)),
            (
                "src/index.ts",
                "import { size as a } from \"./alpha\";\nimport { size as b } from \"./beta\";\nimport { size as c } from \"./gamma\";\nconsole.log(a, b, c);\n",
            ),
            ("src/alpha.ts", "export const size = 1;\n"),
            ("src/beta.ts", "export const size = 2;\n"),
            ("src/gamma.ts", "export const size = 3;\n"),
        ],
        &[],
        &[(
            ".fallowrc.json",
            &config(r#""src/index.ts", "src/alpha.ts""#),
        )],
    );

    assert_eq!(audit(tmp.path(), &[]).introduced, Vec::<String>::new());
}

/// `production.ignore` removes the only file that uses `run`.
#[test]
fn a_production_ignore_edit_introduces_the_unused_export() {
    let config = |ignored: &str| {
        format!(
            r#"{{"entry": ["src/index.ts", "src/dev.ts"], "production": {{"deadCode": true, "ignore": [{ignored}]}}, "rules": {{"unused-export": "error"}}}}"#
        )
    };
    let tmp = change(
        &[
            (".fallowrc.json", &config("")),
            ("src/index.ts", USES_LIB),
            (
                "src/lib.ts",
                "export const used = 1;\nexport const run = () => 2;\n",
            ),
            (
                "src/dev.ts",
                "import { run } from \"./lib\";\nconsole.log(run());\n",
            ),
        ],
        &[],
        &[(".fallowrc.json", &config(r#""src/dev.ts""#))],
    );

    assert_eq!(
        audit(tmp.path(), &[]).introduced,
        ["unused-export src/lib.ts run"]
    );
}

/// A tag, an option or a comment hides an export at the base. The pass with
/// the base config that ignores these exemptions must not make the export look
/// old after the change removes one, and must not introduce a stale comment.
#[test]
fn a_config_edit_keeps_the_exemptions_of_the_base() {
    const TAGGED: &str = "export const used = 1;\n/** @public */\nexport const foo = 2;\n";
    const PLAIN: &str = "export const used = 1;\nexport const foo = 2;\n";
    let config = |entry: &str| {
        format!(
            r#"{{"entry": ["src/{entry}.ts"], "rules": {{"unused-export": "error", "stale-suppression": "error"}}}}"#
        )
    };
    let untagged = change(
        &[
            (".fallowrc.json", &config("boot")),
            ("src/boot.ts", USES_LIB),
            ("src/lib.ts", TAGGED),
        ],
        &[("src/boot.ts", "src/launch.ts")],
        &[(".fallowrc.json", &config("launch")), ("src/lib.ts", PLAIN)],
    );
    assert_eq!(
        audit(untagged.path(), &[]).introduced,
        ["unused-export src/lib.ts foo"]
    );

    let stale = change(
        &[
            (".fallowrc.json", &config("index")),
            ("src/index.ts", USES_LIB),
            (
                "src/lib.ts",
                "export const used = 1;\n/** @public */\n// fallow-ignore-next-line unused-export\nexport const foo = 2;\n",
            ),
        ],
        &[],
        &[(".fallowrc.json", &format!("{}\n", config("index")))],
    );
    assert_eq!(audit(stale.path(), &[]).introduced, Vec::<String>::new());
}

/// The change moves an export out of a file that was an entry point, so the
/// export was in use at the base. A move out of a file that only the base
/// config reaches is still a move.
#[test]
fn a_config_edit_compares_the_source_of_moved_code_with_the_base_config() {
    const MOVED: &str = "export const moved = 2;\n";
    let config = |entries: &str| {
        format!(r#"{{"entry": [{entries}], "rules": {{"unused-export": "error"}}}}"#)
    };
    let imports = "import \"./a\";\nimport \"./b\";\n";
    let was_entry = change(
        &[
            (".fallowrc.json", &config(r#""src/index.ts", "src/a.ts""#)),
            ("src/index.ts", imports),
            ("src/a.ts", MOVED),
            ("src/b.ts", "console.log(1);\n"),
        ],
        &[],
        &[
            (".fallowrc.json", &config(r#""src/index.ts""#)),
            ("src/a.ts", "console.log(2);\n"),
            ("src/b.ts", MOVED),
        ],
    );
    assert_eq!(
        audit(was_entry.path(), &[]).introduced,
        ["unused-export src/b.ts moved"]
    );

    let renamed_entry = change(
        &[
            (".fallowrc.json", &config(r#""src/boot.ts""#)),
            ("src/boot.ts", imports),
            ("src/a.ts", MOVED),
            ("src/b.ts", "console.log(1);\n"),
        ],
        &[("src/boot.ts", "src/launch.ts")],
        &[
            (".fallowrc.json", &config(r#""src/launch.ts""#)),
            ("src/a.ts", "console.log(2);\n"),
            ("src/b.ts", MOVED),
        ],
    );
    assert_eq!(
        audit(renamed_entry.path(), &[]).introduced,
        Vec::<String>::new()
    );
}

/// The base config cannot prove that a file was in use when it hides the file
/// in production mode.
#[test]
fn a_removed_production_ignore_does_not_introduce_an_old_finding() {
    let config = |ignored: &str| {
        format!(
            r#"{{"entry": ["src/index.ts"], "production": {{"deadCode": true, "ignore": [{ignored}]}}, "rules": {{"unused-type": "error"}}}}"#
        )
    };
    let tmp = change(
        &[
            (".fallowrc.json", &config(r#""src/lib.ts""#)),
            ("src/index.ts", USES_LIB),
            ("src/lib.ts", LIB_WITH_TYPE),
        ],
        &[],
        &[(".fallowrc.json", &config(""))],
    );

    assert_eq!(audit(tmp.path(), &[]).introduced, Vec::<String>::new());
}

/// A `usedClassMembers` rule only hides a finding, in the config and in an
/// inline plugin, so its removal does not introduce an old member. A finding
/// has no class ancestry, so a removed scoped rule does not hide the member of
/// an unrelated class that a removed entry point introduces.
#[test]
fn a_removed_class_member_rule_does_not_change_which_code_was_in_use() {
    const RUN: &str = "unused-class-member src/lib.ts run";
    let config = |entries: &str, options: &str| {
        format!(r#"{{"entry": [{entries}], "rules": {{"unused-class-member": "error"}}{options}}}"#)
    };
    let edit = |base: &str, head: &str| {
        let tmp = change(
            &[
                (
                    "package.json",
                    r#"{"name": "app", "private": true, "devDependencies": {"sample": "1.0.0"}}"#,
                ),
                (".fallowrc.json", base),
                (
                    "src/index.ts",
                    "import { Worker } from \"./lib\";\nnew Worker();\n",
                ),
                ("src/lib.ts", "export class Worker { run() {} }\n"),
            ],
            &[],
            &[(".fallowrc.json", head)],
        );
        audit(tmp.path(), &["--no-cache"]).introduced
    };
    let both = r#""src/index.ts", "src/lib.ts""#;
    let one = r#""src/index.ts""#;
    let plugin = |rule: &str| {
        format!(r#", "framework": [{{"name": "sample", "enablers": ["sample"]{rule}}}]"#)
    };
    let member_rule = r#", "usedClassMembers": ["run"]"#;
    let scoped_rule = r#", "usedClassMembers": [{"extends": "Framework", "members": ["run"]}]"#;

    for (base_option, head_option) in [
        (member_rule.to_owned(), String::new()),
        (plugin(member_rule), plugin("")),
    ] {
        assert_eq!(
            edit(&config(one, &base_option), &config(one, &head_option)),
            Vec::<String>::new(),
            "{base_option}"
        );
    }
    for (base_option, head_option) in [
        (scoped_rule.to_owned(), String::new()),
        (plugin(member_rule), plugin("")),
    ] {
        assert_eq!(
            edit(&config(both, &base_option), &config(one, &head_option)),
            [RUN],
            "{base_option}"
        );
    }
}

/// The head config does not reach the library at the base, because the entry
/// point has its old name there. The base config already gave the finding.
#[test]
fn a_renamed_entry_point_does_not_introduce_an_old_finding() {
    let config = |entry: &str| {
        format!(r#"{{"entry": ["src/{entry}.ts"], "rules": {{"unused-type": "error"}}}}"#)
    };
    let edited = format!("{LIB_WITH_TYPE}console.log(used);\n");
    for library in [LIB_WITH_TYPE, &edited] {
        let tmp = change(
            &[
                (".fallowrc.json", &config("boot")),
                ("src/boot.ts", USES_LIB),
                ("src/lib.ts", LIB_WITH_TYPE),
            ],
            &[("src/boot.ts", "src/launch.ts")],
            &[
                (".fallowrc.json", &config("launch")),
                ("src/lib.ts", library),
            ],
        );

        assert_eq!(audit(tmp.path(), &[]).introduced, Vec::<String>::new());
    }
}

/// Git ignores the config, which is a symlink to a tracked file. The commit
/// does not change it, so its findings are old. The base has only the tracked
/// config, where the library is an entry point.
#[cfg(unix)]
#[test]
fn an_ignored_config_symlink_introduces_nothing() {
    let tmp = change(
        &[
            (".gitignore", ".fallow\n*.diff\n.fallowrc.json\n"),
            (
                "next.json",
                r#"{"entry": ["src/index.ts"], "rules": {"unused-type": "error"}}"#,
            ),
            (
                ".fallowrc.jsonc",
                r#"{"entry": ["src/index.ts", "src/lib.ts"], "rules": {"unused-type": "error"}}"#,
            ),
            ("src/index.ts", USES_LIB),
            ("src/lib.ts", LIB_WITH_TYPE),
        ],
        &[],
        &[("note.json", "{}")],
    );
    std::os::unix::fs::symlink("next.json", tmp.path().join(".fallowrc.json")).unwrap();

    assert_eq!(audit(tmp.path(), &[]).introduced, Vec::<String>::new());
}

/// Only an override turns on the rule of the stale suppression.
#[test]
fn a_config_edit_without_effect_does_not_introduce_an_old_stale_suppression() {
    const CONFIG: &str = r#"{"entry": ["src/index.ts"], "rules": {"unresolved-import": "off", "stale-suppression": "error"}, "overrides": [{"files": ["src/**"], "rules": {"unresolved-import": "error"}}]}"#;
    let tmp = change(
        &[
            (".fallowrc.json", CONFIG),
            (
                "src/index.ts",
                "// fallow-ignore-next-line unresolved-import\nimport { used } from \"./lib\";\nconsole.log(used);\n",
            ),
            ("src/lib.ts", "export const used = 1;\n"),
        ],
        &[],
        &[(".fallowrc.json", &format!("{CONFIG}\n"))],
    );

    assert_eq!(audit(tmp.path(), &[]).introduced, Vec::<String>::new());
}

/// The config edit adds the only test that uses the export. The base already
/// had no other use, but `unused-export` is off, so nothing failed there.
#[test]
fn a_config_edit_that_adds_a_test_introduces_the_test_only_export() {
    let config = |ignored: &str| {
        format!(
            r#"{{"entry": ["src/index.ts"], "ignorePatterns": [{ignored}], "rules": {{"unused-export": "off", "test-only-export": "error"}}}}"#
        )
    };
    let tmp = change(
        &[
            (".fallowrc.json", &config(r#""src/lib.test.ts""#)),
            (
                "package.json",
                r#"{"name": "app", "private": true, "devDependencies": {"vitest": "1.0.0"}}"#,
            ),
            ("src/index.ts", USES_LIB),
            (
                "src/lib.ts",
                "export const used = 1;\nexport const helper = 2;\n",
            ),
            (
                "src/lib.test.ts",
                "import { test } from \"vitest\";\nimport { helper } from \"./lib\";\ntest(\"helper\", () => { console.log(helper); });\n",
            ),
        ],
        &[],
        &[(".fallowrc.json", &config(""))],
    );

    assert_eq!(
        audit(tmp.path(), &[]).introduced,
        ["test-only-export src/lib.ts helper"]
    );
}

/// The edit ignores the only file that uses `#lib`, and it makes `src/lib.ts`
/// an entry point, so the suppression hides no finding.
#[test]
fn a_config_edit_introduces_the_package_import_and_the_stale_suppression() {
    let config = |entries: &str, ignored: &str| {
        format!(
            r#"{{"entry": [{entries}], "ignorePatterns": [{ignored}], "rules": {{"unused-package-import": "error", "stale-suppression": "error"}}}}"#
        )
    };
    let tmp = change(
        &[
            (
                ".fallowrc.json",
                &config(r#""src/index.ts", "src/main.ts""#, ""),
            ),
            (
                "package.json",
                r##"{"name": "app", "private": true, "imports": {"#lib": "./src/lib.ts"}}"##,
            ),
            ("src/index.ts", USES_LIB),
            (
                "src/lib.ts",
                "export const used = 1;\n// fallow-ignore-next-line unused-export\nexport const old = 2;\n",
            ),
            (
                "src/main.ts",
                "import { used } from \"#lib\";\nconsole.log(used);\n",
            ),
        ],
        &[],
        &[(
            ".fallowrc.json",
            &config(r#""src/index.ts", "src/lib.ts""#, r#""src/main.ts""#),
        )],
    );

    let introduced = audit(tmp.path(), &[]).introduced;

    for rule in ["unused-package-import", "stale-suppression"] {
        assert!(
            introduced.iter().any(|label| label.starts_with(rule)),
            "{rule}: {introduced:?}"
        );
    }
}

/// The edit is outside the scope, and the finding that it introduced is inside.
#[test]
fn a_scope_without_changed_files_reports_the_finding_that_an_outside_edit_introduced() {
    let tmp = fixture();
    drop_uses(tmp.path());

    let result = audit(tmp.path(), &["src/lib.ts"]);

    assert_eq!(result.code, 1);
    assert_eq!(result.introduced, [ORPHANED[0], ORPHANED[2], ORPHANED[3]]);
    assert!(!result.stderr.contains("checked nothing"));

    let unrelated = audit(tmp.path(), &[".fallowrc.json"]);
    assert_eq!((unrelated.code, unrelated.verdict.as_str()), (0, "pass"));
    assert!(unrelated.stderr.contains("checked nothing"));
}

/// The head still reports the export in `src/a.ts`, although the diff hides it.
/// The export in `src/b.ts` is then a copy, not moved code.
#[test]
fn a_diff_file_does_not_make_a_copied_export_look_moved() {
    const RULES: &str = r#"{"entry": ["src/index.ts"], "rules": {"duplicate-export": "off", "unused-export": "error"}}"#;
    let tmp = change(
        &[
            (".fallowrc.json", RULES),
            ("src/index.ts", "import \"./a\";\nimport \"./b\";\n"),
            (
                "src/a.ts",
                "export const shared = 1;\nconsole.log(1);\nconsole.log(2);\nconsole.log(3);\nconsole.log(4);\nconsole.log(5);\n",
            ),
            ("src/b.ts", "console.log(5);\n"),
        ],
        &[],
        &[
            (
                "src/a.ts",
                "export const shared = 1;\nconsole.log(1);\nconsole.log(2);\nconsole.log(3);\nconsole.log(4);\nconsole.log(6);\n",
            ),
            ("src/b.ts", "console.log(5);\nexport const shared = 1;\n"),
        ],
    );

    let result = audit(tmp.path(), &["--diff-file", "pr.diff"]);

    assert_eq!(result.code, 1);
    assert_eq!(result.introduced, ["unused-export src/b.ts shared"]);
}

/// Two stale suppressions of one rule have the same identity. The one on the
/// added line is the new one, also when it comes first in the file.
#[test]
fn the_equal_finding_on_the_added_line_is_the_introduced_one() {
    const OLD: &str = "// fallow-ignore-next-line unused-export -- old\nexport const kept = 1;\n";
    let new =
        format!("// fallow-ignore-next-line unused-export -- new\nexport const now = 2;\n{OLD}");
    let tmp = change(
        &[
            (".fallowrc.json", r#"{"entry": ["src/index.ts"]}"#),
            (
                "src/index.ts",
                "import { kept } from \"./lib\";\nconsole.log(kept);\n",
            ),
            ("src/lib.ts", OLD),
        ],
        &[],
        &[
            (
                "src/index.ts",
                "import { kept, now } from \"./lib\";\nconsole.log(kept, now);\n",
            ),
            ("src/lib.ts", &new),
        ],
    );

    let dir = tmp.path();
    let origins = |extra: &[&str]| -> Vec<(u64, bool)> {
        let mut args = vec!["audit", "--base", "main", "--format", "json", "--quiet"];
        args.extend_from_slice(extra);
        parse_json(&run_fallow_raw_in_dir(dir, &args))["dead_code"]["findings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|finding| {
                (
                    finding["location"]["line"].as_u64().unwrap(),
                    finding["details"]["introduced"].as_bool().unwrap(),
                )
            })
            .collect()
    };
    assert_eq!(origins(&[]), [(1, true), (3, false)]);

    // The baseline accepts the old one.
    git(dir, &["checkout", "main"]);
    run_fallow_raw_in_dir(
        dir,
        &["dead-code", "--save-baseline", "base.diff", "--quiet"],
    );
    git(dir, &["checkout", "head"]);
    assert_eq!(origins(&["--dead-code-baseline", "base.diff"]), [(1, true)]);
}

/// Issue #7979: in an untouched file with two equal suppressions where only
/// the later one was stale at the base, the earlier one is introduced when it
/// becomes stale on both cold and cached base snapshots.
#[test]
fn the_equal_suppression_in_an_untouched_file_keeps_its_base_line() {
    const LIB: &str = concat!(
        "// fallow-ignore-next-line unused-export\n",
        "export const first = 1;\n",
        "// fallow-ignore-next-line unused-export\n",
        "export const second = 2;\n",
    );
    let tmp = change(
        &[
            (
                ".fallowrc.json",
                r#"{"entry": ["src/index.ts"], "rules": {"stale-suppression": "error"}}"#,
            ),
            (
                "src/index.ts",
                "import { second } from \"./lib\";\nconsole.log(second);\n",
            ),
            ("src/lib.ts", LIB),
        ],
        &[],
        &[(
            "src/index.ts",
            "import { first, second } from \"./lib\";\nconsole.log(first, second);\n",
        )],
    );

    let dir = tmp.path();
    let origins = |extra: &[&str]| -> Vec<(u64, bool)> {
        let mut args = vec!["audit", "--base", "main", "--format", "json", "--quiet"];
        args.extend_from_slice(extra);
        let output = run_fallow_raw_in_dir(dir, &args);
        assert_eq!(output.code, 1, "stderr: {}", output.stderr);
        parse_json(&output)["dead_code"]["findings"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|finding| {
                finding["rule"].as_str() == Some("stale-suppression")
                    && finding["location"]["path"].as_str() == Some("src/lib.ts")
            })
            .map(|finding| {
                (
                    finding["location"]["line"].as_u64().unwrap(),
                    finding["details"]["introduced"].as_bool().unwrap(),
                )
            })
            .collect()
    };

    assert_eq!(origins(&["--no-cache"]), [(1, true)]);
    // Cold cache write, then warm cache hit.
    assert_eq!(origins(&[]), [(1, true)]);
    assert_eq!(origins(&[]), [(1, true)]);
    // A new file forces the worktree base path instead of in-memory replay.
    fs::write(dir.join("notes.config.ts"), "export default {};\n").unwrap();
    commit_all(dir, "force worktree base");
    assert_eq!(origins(&["--no-cache"]), [(1, true)]);
}

const EXPORT_RULE: &str = r#"{"entry": ["src/index.ts"], "rules": {"duplicate-export": "off", "unused-export": "error"}}"#;
const SHARED: &str = "export const shared = 1;\n";

/// A change of `src/a.ts` to `a` that also adds the export of `src/a.ts` to
/// `src/b.ts`.
fn add_shared_export(a: &str) -> TempDir {
    change(
        &[
            (".fallowrc.json", EXPORT_RULE),
            ("src/index.ts", "import \"./a\";\nimport \"./b\";\n"),
            ("src/a.ts", SHARED),
            ("src/b.ts", "console.log(5);\n"),
        ],
        &[],
        &[
            ("src/a.ts", a),
            ("src/b.ts", &format!("console.log(5);\n{SHARED}")),
        ],
    )
}

/// The head still has the export in `src/a.ts`, although the baseline or the
/// path argument hides it. The export in `src/b.ts` is then a copy.
#[test]
fn a_hidden_finding_is_no_origin_of_moved_code() {
    let copied = add_shared_export(&format!("{SHARED}console.log(2);\n"));
    let dir = copied.path();
    git(dir, &["checkout", "main"]);
    let saved = run_fallow_raw_in_dir(
        dir,
        &["dead-code", "--save-baseline", "base.diff", "--quiet"],
    );
    git(dir, &["checkout", "head"]);
    assert!(dir.join("base.diff").exists(), "{}", saved.stderr);
    let moved = add_shared_export("console.log(2);\n");

    for extra in [&["--dead-code-baseline", "base.diff"][..], &["src/b.ts"]] {
        assert_eq!(
            audit(dir, extra).introduced,
            ["unused-export src/b.ts shared"],
            "{extra:?}"
        );
    }
    assert_eq!(
        audit(moved.path(), &["src/b.ts"]).inherited,
        ["unused-export src/b.ts shared"]
    );
}

/// One old export moves, and a second new one is a copy. The path argument does
/// not change which of them is the copy.
#[test]
fn a_scope_path_does_not_change_which_copy_is_new() {
    let new = format!("console.log(5);\n{SHARED}");
    let tmp = change(
        &[
            (".fallowrc.json", EXPORT_RULE),
            (
                "src/index.ts",
                "import \"./a\";\nimport \"./b\";\nimport \"./c\";\n",
            ),
            ("src/a.ts", SHARED),
            ("src/b.ts", "console.log(5);\n"),
            ("src/c.ts", "console.log(5);\n"),
        ],
        &[],
        &[
            ("src/a.ts", "console.log(2);\n"),
            ("src/b.ts", &new),
            ("src/c.ts", &new),
        ],
    );

    for extra in [&[][..], &["src/c.ts"]] {
        assert_eq!(
            audit(tmp.path(), extra).introduced,
            ["unused-export src/c.ts shared"],
            "{extra:?}"
        );
    }
    assert_eq!(
        audit(tmp.path(), &["src/b.ts"]).introduced,
        Vec::<String>::new()
    );
}

/// A diff file can cover only a part of the change.
#[test]
fn a_partial_diff_file_does_not_make_moved_code_look_new() {
    let tmp = add_shared_export("console.log(2);\n");
    let dir = tmp.path();
    fs::write(
        dir.join("pr.diff"),
        git_capture(dir, &["diff", "main", "--", "src/a.ts"]),
    )
    .unwrap();

    let result = audit(dir, &["--diff-file", "pr.diff"]);

    assert_eq!((result.code, result.introduced), (0, Vec::new()));
    assert_eq!(result.inherited, ["unused-export src/b.ts shared"]);
}

/// A diff of only the new path of a renamed file shows the whole file as added.
/// The export in it is still old code that lost its last use.
#[test]
fn a_partial_diff_file_does_not_make_a_renamed_export_look_moved() {
    let uses_b = "import \"./a\";\nimport { shared } from \"./b\";\nconsole.log(shared);\n";
    let tmp = change(
        &[
            (".fallowrc.json", EXPORT_RULE),
            ("src/index.ts", uses_b),
            ("src/a.ts", SHARED),
            ("src/b.ts", &format!("console.log(5);\n{SHARED}")),
        ],
        &[("src/b.ts", "src/c.ts")],
        &[
            ("src/index.ts", "import \"./a\";\nimport \"./c\";\n"),
            ("src/a.ts", "console.log(2);\n"),
        ],
    );
    let dir = tmp.path();
    fs::write(
        dir.join("pr.diff"),
        git_capture(dir, &["diff", "main", "--", "src/c.ts"]),
    )
    .unwrap();

    for extra in [&[][..], &["--diff-file", "pr.diff"]] {
        assert_eq!(
            audit(dir, extra).introduced,
            ["unused-export src/c.ts shared"],
            "{extra:?}"
        );
    }
}

/// `src/b.ts` was an entry point, so its export is new unused code, and the
/// export of `src/a.ts` moved to it or to `src/c.ts`. The path argument hides
/// `src/b.ts`, but the export in `src/c.ts` stays a new one.
#[test]
fn a_hidden_finding_that_the_config_introduced_is_no_origin_of_moved_code() {
    let config = |entries: &str| {
        format!(
            r#"{{"entry": [{entries}], "rules": {{"duplicate-export": "off", "unused-export": "error"}}}}"#
        )
    };
    let tmp = change(
        &[
            (".fallowrc.json", &config(r#""src/index.ts", "src/b.ts""#)),
            (
                "src/index.ts",
                "import \"./a\";\nimport \"./b\";\nimport \"./c\";\n",
            ),
            ("src/a.ts", SHARED),
            ("src/b.ts", SHARED),
            ("src/c.ts", "console.log(5);\n"),
        ],
        &[],
        &[
            (".fallowrc.json", &config(r#""src/index.ts""#)),
            ("src/a.ts", "console.log(2);\n"),
            ("src/b.ts", "export const shared = 2;\n"),
            ("src/c.ts", &format!("console.log(5);\n{SHARED}")),
        ],
    );

    for extra in [&[][..], &["src/c.ts"]] {
        let introduced = audit(tmp.path(), extra).introduced;
        assert!(
            introduced.contains(&"unused-export src/c.ts shared".to_owned()),
            "{extra:?}: {introduced:?}"
        );
    }
}

/// Commit `files` on `main`, and merge `main` into the branch of [`change`].
fn merge_main_with(dir: &Path, files: &[(&str, &str)]) {
    git(dir, &["remote", "add", "origin", &dir.to_string_lossy()]);
    git(dir, &["update-ref", "refs/remotes/origin/head", "head"]);
    git(dir, &["branch", "--set-upstream-to", "origin/head"]);
    git(dir, &["checkout", "main"]);
    for (path, content) in files {
        fs::write(dir.join(path), content).unwrap();
    }
    commit_all(dir, "change the default branch");
    git(dir, &["update-ref", "refs/remotes/origin/main", "main"]);
    git(dir, &["checkout", "head"]);
    git(dir, &["merge", "--no-ff", "--no-edit", "origin/main"]);
}

/// The branch merges an unused class from `main`, starts to use it and adds a
/// member. The unused class is no evidence for the new member.
#[test]
fn a_merged_unused_class_does_not_hide_a_new_member() {
    const CONFIG: &str =
        r#"{"entry": ["src/index.ts"], "rules": {"unused-class-member": "error"}}"#;
    let tmp = change(
        &[
            (".fallowrc.json", CONFIG),
            ("src/index.ts", USES_LIB),
            ("src/lib.ts", "export const used = 1;\n"),
        ],
        &[],
        &[("note.txt", "note\n")],
    );
    let dir = tmp.path();
    let library = |members: &str| {
        format!("export const used = 1;\n/** @public */\nexport class Box {{ {members} }}\n")
    };
    merge_main_with(dir, &[("src/lib.ts", &library("live() {}"))]);
    fs::write(dir.join(".fallowrc.json"), format!("{CONFIG}\n")).unwrap();
    fs::write(
        dir.join("src/index.ts"),
        "import { Box, used } from \"./lib\";\nconsole.log(used);\nnew Box().live();\n",
    )
    .unwrap();
    fs::write(dir.join("src/lib.ts"), library("live() {} dead() {}")).unwrap();
    commit_all(dir, "use the class and add a member");

    assert_eq!(
        audit_against(dir, None, &[]).introduced,
        ["unused-class-member src/lib.ts dead"]
    );
}

/// `main` adds a library as an entry point, and the branch merges `main` but
/// keeps its own entry points. The library was in use on `main`, so its unused
/// type is new, also against the merged commit.
#[test]
fn a_merged_default_branch_commit_compares_with_its_own_config() {
    let config =
        |entry: &str| format!(r#"{{"entry": [{entry}], "rules": {{"unused-type": "error"}}}}"#);
    let branch_config = config(r#""src/index.ts""#);
    let tmp = change(
        &[
            (".fallowrc.json", &branch_config),
            ("src/index.ts", "console.log(1);\n"),
        ],
        &[],
        &[("note.txt", "note\n")],
    );
    let dir = tmp.path();
    let main_config = config(r#""src/index.ts", "src/lib.ts""#);
    merge_main_with(
        dir,
        &[
            (".fallowrc.json", &main_config),
            ("src/index.ts", USES_LIB),
            ("src/lib.ts", LIB_WITH_TYPE),
        ],
    );
    fs::write(dir.join(".fallowrc.json"), &branch_config).unwrap();
    commit_all(dir, "keep the entry points of the branch");

    assert_eq!(
        audit_against(dir, None, &[]).introduced,
        ["unused-type src/lib.ts Shape"]
    );
}

/// Issue #7980: inline file suppressions, inline export suppressions, and
/// `@expected-unused` tags hide base declarations and members during a config
/// change, so those pre-existing findings must stay inherited while genuinely
/// new findings and newly stale suppressions stay introduced.
#[test]
fn inline_and_expected_unused_suppressions_do_not_introduce_old_findings_after_config_change() {
    // Case 1: `fallow-ignore-file unused-file` becomes reachable via config.
    let case1 = change(
        &[
            (".fallowrc.json", r#"{"entry": ["src/index.ts"]}"#),
            ("src/index.ts", "export const start = 1;\n"),
            (
                "src/lib.ts",
                concat!(
                    "// fallow-ignore-file unused-file\n",
                    "export const used = 1;\n",
                    "export const extra = 2;\n",
                    "export type Extra = { x: number };\n",
                    "export enum Color { Red, Blue }\n",
                ),
            ),
            (
                "src/other.ts",
                "import { used, Color } from \"./lib\";\nconsole.log(used, Color.Red);\n",
            ),
        ],
        &[],
        &[(
            ".fallowrc.json",
            r#"{"entry": ["src/index.ts", "src/other.ts"]}"#,
        )],
    );
    let r1 = audit(case1.path(), &[]);
    assert_eq!(
        r1.code, 0,
        "case 1 should not fail on old findings: {:?}",
        r1.introduced
    );
    assert_eq!(
        r1.introduced,
        ["stale-suppression src/lib.ts "],
        "case 1 should introduce only the newly stale suppression"
    );
    assert_eq!(
        audit(case1.path(), &[]).introduced,
        ["stale-suppression src/lib.ts "],
        "case 1 warm cache should match cold cache"
    );

    // Case 2: `fallow-ignore-next-line unused-export` hides an unreferenced
    // parent enum on base while `unused-file` is off and `ignorePatterns`
    // hides its importer.
    let case2 = change(
        &[
            (
                ".fallowrc.json",
                r#"{"entry": ["src/index.ts"], "rules": {"unused-file": "off"}, "ignorePatterns": ["src/other.ts"]}"#,
            ),
            (
                "src/index.ts",
                "import { used } from \"./lib\";\nexport const start = used;\n",
            ),
            (
                "src/lib.ts",
                concat!(
                    "export const used = 1;\n",
                    "// fallow-ignore-next-line unused-export\n",
                    "export enum Color { Red, Blue }\n",
                ),
            ),
            (
                "src/other.ts",
                "import { Color } from \"./lib\";\nconsole.log(Color.Red);\n",
            ),
        ],
        &[],
        &[(
            ".fallowrc.json",
            r#"{"entry": ["src/index.ts", "src/other.ts"], "rules": {"unused-file": "off"}}"#,
        )],
    );
    let r2 = audit(case2.path(), &[]);
    assert_eq!(
        r2.introduced,
        ["stale-suppression src/lib.ts "],
        "case 2 should keep Color.Blue inherited while reporting the stale suppression"
    );
    assert_eq!(
        audit(case2.path(), &[]).introduced,
        ["stale-suppression src/lib.ts "],
        "case 2 warm cache should match cold cache"
    );
}

/// Issue #7980 (case 3): `@expected-unused` on an unreferenced parent enum on
/// base stays inherited after an unrelated config edit imports a member
/// (positive control: a newly unused member in a used enum is still introduced).
#[test]
fn expected_unused_parent_export_does_not_introduce_old_members_after_config_change() {
    let case3 = change(
        &[
            (".fallowrc.json", r#"{"entry": ["src/index.ts"]}"#),
            (
                "src/index.ts",
                "import { used, Active } from \"./lib\";\nexport const start = used + Active.One + Active.Two;\n",
            ),
            (
                "src/lib.ts",
                concat!(
                    "export const used = 1;\n",
                    "/** @expected-unused */\n",
                    "export enum Color { Red, Blue }\n",
                    "export enum Active { One, Two }\n",
                ),
            ),
        ],
        &[],
        &[
            (
                ".fallowrc.json",
                r#"{"entry": ["src/index.ts"], "ignoreDependencies": ["foo"]}"#,
            ),
            (
                "src/index.ts",
                "import { used, Color, Active } from \"./lib\";\nexport const start = used + Color.Red + Active.One;\n",
            ),
        ],
    );
    let r3 = audit(case3.path(), &[]);
    assert_eq!(
        r3.introduced,
        [
            "stale-suppression src/lib.ts ",
            "unused-enum-member src/lib.ts Two",
        ],
        "case 3 should keep Color.Blue inherited while introducing Active.Two and the stale tag"
    );
    assert_eq!(
        audit(case3.path(), &[]).introduced,
        [
            "stale-suppression src/lib.ts ",
            "unused-enum-member src/lib.ts Two",
        ],
        "case 3 warm cache should match cold cache"
    );
}
