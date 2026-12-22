//! The scope and the warnings of a supplied diff: the path prefixes that git
//! can write, text that is not a diff, and a diff with no added lines.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

use std::fs;
use std::path::Path;
use std::process::Stdio;

use crate::common::{commit_all, fallow_command, git, git_capture, run_fallow_in_root};

/// A pure rename adds no line, but it touches the renamed file. A finding that
/// is anchored to the whole file (here an unused file) still passes the
/// filter, and a dependency finding bypasses it. The warning must say so.
#[test]
fn a_pure_rename_warns_that_file_and_dependency_findings_still_pass() {
    let tmp = tempfile::tempdir().expect("temp dir");
    let root = tmp.path();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(
        root.join("package.json"),
        r#"{ "name": "rename-fixture", "main": "src/index.ts", "dependencies": { "left-pad": "1.0.0" } }"#,
    )
    .unwrap();
    fs::write(root.join("src/index.ts"), "export const used = 1;\n").unwrap();
    fs::write(root.join("src/orphan.ts"), "export const orphan = 1;\n").unwrap();
    fs::write(
        root.join("rename.diff"),
        "diff --git a/src/old.ts b/src/orphan.ts\n\
         similarity index 100%\n\
         rename from src/old.ts\n\
         rename to src/orphan.ts\n",
    )
    .unwrap();
    let diff = root.join("rename.diff");

    let output = run_fallow_in_root(
        "dead-code",
        root,
        &[
            "--no-cache",
            "--diff-file",
            diff.to_str().expect("utf-8 path"),
            "--format",
            "json",
        ],
    );

    let json = crate::common::parse_analysis(&output);
    let unused: Vec<&str> = json["unused_files"]
        .as_array()
        .expect("unused_files array")
        .iter()
        .filter_map(|finding| finding["path"].as_str())
        .collect();
    assert_eq!(unused, vec!["src/orphan.ts"], "{json}");
    assert_eq!(
        json["unused_dependencies"].as_array().map_or(0, Vec::len),
        1,
        "{json}"
    );
    assert!(
        output.stderr.contains("parsed 0 added lines")
            && output.stderr.contains("Dependency findings")
            && output.stderr.contains("findings on a whole touched file"),
        "stderr: {}",
        output.stderr
    );
    assert!(
        !output.stderr.contains("no findings will pass"),
        "stderr: {}",
        output.stderr
    );
}

/// A commit that adds an unused export and renames a file. The rename has no
/// path prefix in any diff style, so a reader that drops prefixed paths still
/// finds one file.
fn changed_project() -> tempfile::TempDir {
    let tmp = tempfile::tempdir().expect("temp dir");
    let root = tmp.path();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(
        root.join("package.json"),
        r#"{ "name": "diff-style", "main": "src/index.ts" }"#,
    )
    .unwrap();
    fs::write(
        root.join("src/index.ts"),
        "import { add } from './math';\nconsole.log(add(1, 2));\n",
    )
    .unwrap();
    let math = "export function add(a: number, b: number) { return a + b; }\n";
    fs::write(root.join("src/math.ts"), math).unwrap();
    fs::write(root.join("src/old.ts"), "export const old = 1;\n").unwrap();
    git(root, &["init", "-q", "-b", "main"]);
    commit_all(root, "base");
    fs::write(
        root.join("src/math.ts"),
        format!("{math}export function sub(a: number, b: number) {{ return a - b; }}\n"),
    )
    .unwrap();
    fs::rename(root.join("src/old.ts"), root.join("src/moved.ts")).unwrap();
    commit_all(root, "change");
    tmp
}

/// Run `args` with `diff` as `--diff-file` or on stdin. Returns the exit code
/// and the JSON document.
fn run_with_diff(root: &Path, args: &[&str], diff: &str, stdin: bool) -> (i32, serde_json::Value) {
    use std::io::Write as _;

    let mut patch = tempfile::NamedTempFile::new().unwrap();
    patch.write_all(diff.as_bytes()).unwrap();
    let mut command = fallow_command();
    command
        .args(args)
        .arg("--root")
        .arg(root)
        .args(["--no-cache", "--format", "json", "--quiet"]);
    if stdin {
        command
            .arg("--diff-stdin")
            .stdin(Stdio::from(fs::File::open(patch.path()).unwrap()));
    } else {
        command.arg("--diff-file").arg(patch.path());
    }
    let output = command.output().unwrap();
    let json = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "{error}: {} {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    });
    (output.status.code().expect("exit code"), json)
}

#[test]
fn a_diff_without_the_default_prefixes_keeps_the_same_scope() {
    let project = changed_project();
    let root = project.path();
    let range = ["HEAD~1", "HEAD"];
    let diff = |config: &str, flag: &str| {
        let mut args = vec!["-c", config, "diff", flag];
        // A diff between a commit and the index gets the mnemonic prefixes.
        if config.starts_with("diff.mnemonicPrefix=true") {
            args.extend(["--cached", range[0]]);
        } else {
            args.extend(range);
        }
        format!("{}\n", git_capture(root, &args))
    };
    let bare = diff("diff.mnemonicPrefix=false", "--no-prefix");
    assert!(bare.contains("\n+++ src/math.ts\n"), "{bare}");
    let mnemonic = diff("diff.mnemonicPrefix=true", "--patch");
    assert!(mnemonic.contains("\n+++ i/src/math.ts\n"), "{mnemonic}");

    for text in [&bare, &mnemonic] {
        for stdin in [false, true] {
            let (code, json) = run_with_diff(root, &["audit", "--base", "HEAD~1"], text, stdin);
            assert_eq!((code, &json["verdict"]), (1, &"fail".into()), "{json}");

            let (_, json) = run_with_diff(root, &["dead-code"], text, stdin);
            assert_eq!(json["summary"]["unused_exports"], 1, "{json}");

            #[cfg(feature = "mutation")]
            {
                let args = ["mutation", "--plan", "--changed-since", "HEAD~1"];
                let (code, json) = run_with_diff(root, &args, text, stdin);
                assert_eq!(code, 0, "{json}");
                assert!(!json["mutants"].as_array().unwrap().is_empty(), "{json}");
            }
        }
    }
}

/// A gate must not pass because it could not read its input.
#[test]
fn text_that_is_not_a_diff_exits_2() {
    let project = changed_project();
    let root = project.path();
    let custom_prefix = "diff --git left/src/math.ts right/src/math.ts\n\
                         --- left/src/math.ts\n+++ right/src/math.ts\n@@ -0,0 +1 @@\n+x\n";
    let header = "diff --git a/src/math.ts b/src/math.ts\n--- a/src/math.ts\n";
    let no_destination = header.to_owned();
    let no_hunk = format!("{header}+++ b/src/math.ts\n");
    let short_hunk = format!("{no_hunk}@@ -1 +1,2 @@\n export function add() {{}}\n");
    let other_file = format!("{header}+++ b/src/index.ts\n@@ -0,0 +1 @@\n+x\n");
    for text in [
        "garbage",
        custom_prefix,
        &no_destination,
        &no_hunk,
        &short_hunk,
        &other_file,
    ] {
        for stdin in [false, true] {
            for args in [
                &["audit", "--base", "HEAD~1"][..],
                &["dead-code"],
                &["duplication"],
                &["health"],
                #[cfg(feature = "mutation")]
                &["mutation", "--plan", "--changed-since", "HEAD~1"],
            ] {
                let (code, json) = run_with_diff(root, args, text, stdin);
                assert_eq!(code, 2, "{args:?} {json}");
                assert_eq!(json["exit_code"], 2, "{args:?} {json}");
            }
        }
    }
    let (_, json) = run_with_diff(root, &["dead-code"], "garbage", false);
    let request = &json["request_outcomes"]["diff-filter"];
    assert_eq!(request["status"], "not-applied", "{json}");
    assert_eq!(request["reason"], "unreadable", "{json}");
}

/// A file name can hold a character that reorders the text after it. The
/// terminal must show the escape and not the reordered name.
#[test]
fn a_diff_warning_escapes_a_control_character_in_the_file_name() {
    let project = changed_project();
    let root = project.path();
    let dir = tempfile::tempdir().expect("temp dir");
    for (text, expected) in [
        ("garbage", "as a complete unified diff"),
        ("", "parsed 0 added lines"),
    ] {
        let patch = dir.path().join("pr\u{202e}ffid.txt");
        fs::write(&patch, text).unwrap();
        let output = crate::common::run_fallow_in_root(
            "dead-code",
            root,
            &["--diff-file", patch.to_str().expect("utf8 path")],
        );
        let stderr = &output.stderr;
        assert!(stderr.contains(expected), "{stderr}");
        assert!(stderr.contains(r"pr\u{202E}ffid.txt"), "{stderr}");
        assert!(!stderr.contains('\u{202e}'), "{stderr:?}");
    }
}

#[test]
fn an_empty_diff_is_a_change_without_files() {
    let project = changed_project();
    let root = project.path();
    for text in ["", "\n"] {
        for stdin in [false, true] {
            let (code, json) = run_with_diff(root, &["dead-code"], text, stdin);
            assert_eq!(code, 0, "{json}");
            assert_eq!(json["total_findings"], 0, "{json}");
            let (code, json) = run_with_diff(root, &["audit", "--base", "HEAD~1"], text, stdin);
            assert_eq!((code, &json["verdict"]), (0, &"pass".into()), "{json}");
        }
    }
}
