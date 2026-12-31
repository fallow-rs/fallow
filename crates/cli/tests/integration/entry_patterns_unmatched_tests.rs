//! The `entry`, `supportEntry` and `dynamicallyLoaded` patterns that match no
//! file (issue #8147).

use std::path::Path;

use serde_json::{Value, json};

use crate::common::{CommandOutput, commit_all, git, parse_analysis, run_fallow_raw};

const KINDS: [&str; 3] = [
    "entry-pattern-unmatched",
    "support-entry-pattern-unmatched",
    "dynamically-loaded-pattern-unmatched",
];

fn write(root: &Path, path: &str, content: &str) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("create directory");
    std::fs::write(path, content).expect("write file");
}

fn run(root: &Path, args: &[&str]) -> CommandOutput {
    let root = root.to_string_lossy();
    let mut all = vec![args[0], "--root", root.as_ref(), "--no-cache"];
    all.extend_from_slice(&args[1..]);
    run_fallow_raw(&all)
}

fn json_run(root: &Path, extra: &[&str]) -> Value {
    let mut args = vec!["dead-code", "--format", "json", "--quiet"];
    args.extend_from_slice(extra);
    parse_analysis(&run(root, &args))
}

/// `(kind, pattern)` of each unmatched entry pattern.
fn unmatched(envelope: &Value) -> Vec<(String, String)> {
    envelope["workspace_diagnostics"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|entry| KINDS.iter().any(|kind| entry["kind"] == *kind))
        .map(|entry| {
            assert_eq!(entry["path"], ".");
            assert!(entry.get("degrades_analysis").is_none(), "{entry}");
            (
                entry["kind"].as_str().expect("kind").to_owned(),
                entry["pattern"].as_str().expect("pattern").to_owned(),
            )
        })
        .collect()
}

fn pair(kind: usize, pattern: &str) -> (String, String) {
    (KINDS[kind].to_owned(), pattern.to_owned())
}

/// A workspace project with a Vitest dependency, so plugin patterns without
/// a matching file are part of each run.
fn project(config: &Value) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temporary project");
    let root = dir.path();
    write(
        root,
        "package.json",
        r#"{"name":"repro","private":true,"main":"src/index.ts","workspaces":["packages/*"],"devDependencies":{"vitest":"4.0.0"}}"#,
    );
    write(root, "src/index.ts", "console.log(1);\n");
    write(root, "scripts/build.ts", "console.log(2);\n");
    write(root, "locales/en.json", "{}\n");
    write(root, "packages/a/package.json", r#"{"name":"a"}"#);
    write(root, "packages/a/tools/run.ts", "console.log(3);\n");
    write(root, ".gitignore", "dist\n");
    write(root, "dist/cli.js", "console.log(4);\n");
    write(root, ".fallowrc.json", &config.to_string());
    git(root, &["init", "-b", "main"]);
    commit_all(root, "initial");
    dir
}

fn stale_config() -> Value {
    json!({
        "entry": ["scripts/build.ts", "scripts/biuld.ts", "./packages/a/tools/*.ts", "packages/b/**/*.ts", "!scripts/old.ts"],
        "supportEntry": ["scripts/*.ts", "scripts/deploy.ts"],
        "dynamicallyLoaded": ["locales/**/*.json", "plugins/**/*.ts"],
    })
}

fn stale_patterns() -> Vec<(String, String)> {
    vec![
        pair(0, "scripts/biuld.ts"),
        pair(0, "packages/b/**/*.ts"),
        pair(0, "!scripts/old.ts"),
        pair(1, "scripts/deploy.ts"),
        pair(2, "plugins/**/*.ts"),
    ]
}

#[test]
fn each_setting_reports_its_stale_patterns_for_every_scope() {
    let dir = project(&stale_config());
    let root = dir.path();
    for scope in [
        &[][..],
        &["--changed-since", "HEAD"],
        &["--workspace", "a"],
        &["--file", "src/index.ts"],
    ] {
        assert_eq!(
            unmatched(&json_run(root, scope)),
            stale_patterns(),
            "{scope:?}"
        );
    }
    assert_eq!(unmatched(&json_run(root, &["--production"])), vec![]);
}

#[test]
fn audit_and_the_combined_run_carry_the_entries() {
    let dir = project(&stale_config());
    let root = dir.path();
    write(root, "src/index.ts", "console.log(5);\n");
    let audit = parse_analysis(&run(
        root,
        &["audit", "--base", "HEAD", "--format", "json", "--quiet"],
    ));
    // An audit sorts the diagnostics of its analyses by path and kind.
    let mut in_audit = unmatched(&audit);
    let mut expected = stale_patterns();
    in_audit.sort();
    expected.sort();
    assert_eq!(in_audit, expected);

    let root_arg = root.to_string_lossy();
    let combined = parse_analysis(&run_fallow_raw(&[
        "--root",
        root_arg.as_ref(),
        "--no-cache",
        "--format",
        "json",
        "--quiet",
    ]));
    assert_eq!(unmatched(&combined), stale_patterns());
}

#[test]
fn a_pattern_that_matches_a_project_file_gives_no_entry() {
    let dir = project(&json!({
        "entry": ["scripts/{build,gone}.ts", "vendor/lib.js"],
        "supportEntry": ["packages/a/tools/run.ts"],
        "dynamicallyLoaded": ["locales/*.json", ".storybook/main.ts"],
        "ignorePatterns": ["vendor/**"],
        "ignoreWorkspaces": ["a"],
    }));
    let root = dir.path();
    write(root, "vendor/lib.js", "");
    write(root, ".storybook/main.ts", "export default {};\n");
    assert_eq!(unmatched(&json_run(root, &[])), vec![]);
}

#[test]
fn a_gitignored_file_is_no_match() {
    let dir = project(&json!({ "entry": ["dist/cli.js"] }));
    let envelope = json_run(dir.path(), &[]);
    assert_eq!(unmatched(&envelope), vec![pair(0, "dist/cli.js")]);
    assert!(
        envelope["workspace_diagnostics"]
            .to_string()
            .contains("Fallow skips the files that .gitignore excludes")
    );
}

#[test]
fn human_output_has_one_note_line_per_setting_and_hint() {
    let dir = project(&stale_config());
    let output = run(dir.path(), &["dead-code"]);
    let notes: Vec<&str> = output
        .stderr
        .lines()
        .filter(|line| line.contains("matched no file this run"))
        .collect();
    let hint = "patterns are project-root-relative file globs, and fallow skips files in .gitignore; check for typos";
    assert_eq!(
        notes,
        vec![
            format!(
                "Note: entry patterns matched no file this run: scripts/biuld.ts, packages/b/**/*.ts ({hint})."
            ),
            "Note: entry pattern matched no file this run: !scripts/old.ts (a ! prefix does not \
             exclude files in this list; remove the entry)."
                .to_owned(),
            format!(
                "Note: supportEntry pattern matched no file this run: scripts/deploy.ts ({hint})."
            ),
            format!(
                "Note: dynamicallyLoaded pattern matched no file this run: plugins/**/*.ts ({hint})."
            ),
        ]
    );
}

#[test]
fn sarif_and_markdown_carry_the_entries() {
    let dir = project(&stale_config());
    let root = dir.path();
    let sarif = run(root, &["dead-code", "--format", "sarif", "--quiet"]).stdout;
    for kind in KINDS {
        assert!(sarif.contains(kind), "{kind}: {sarif}");
    }
    let markdown = run(root, &["dead-code", "--format", "markdown", "--quiet"]).stdout;
    for line in [
        "- `entry`: `scripts/biuld.ts` matched nothing in this run",
        "- `supportEntry`: `scripts/deploy.ts` matched nothing in this run",
        "- `dynamicallyLoaded`: `plugins/**/*.ts` matched nothing in this run",
    ] {
        assert!(markdown.contains(line), "{line}: {markdown}");
    }
}
