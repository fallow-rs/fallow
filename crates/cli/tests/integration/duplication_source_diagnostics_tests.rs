//! Duplication reports and source diagnostics with and without cached tokens.

#![allow(
    clippy::expect_used,
    reason = "tests use expect to keep fixture setup concise"
)]

use std::path::Path;

use crate::common::{
    canonical_report, commit_all, git, parse_json, run_fallow_raw_in_dir,
    run_fallow_raw_in_dir_with_env,
};

const FUNCTION: &str = "export function sum(values: number[], scale: number): number {
  let total = 0;
  for (const value of values) {
    total += value > 0 ? value * scale : value - scale;
  }
  return total;
}
";

/// The kind and the path of each source diagnostic of one run.
fn source_entries(root: &Path, args: &[&str]) -> Vec<(String, String)> {
    let common = ["--format", "json", "--quiet"];
    let output = run_fallow_raw_in_dir(root, &[args, &common].concat());
    let mut entries: Vec<_> = parse_json(&output)["workspace_diagnostics"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|entry| {
            let text = |key: &str| entry[key].as_str().expect("a string field").to_owned();
            (text("kind"), text("path"))
        })
        .filter(|(kind, _)| kind.starts_with("source-"))
        .collect();
    entries.sort();
    entries
}

/// The token cache shards one level below `dir`.
fn cache_files(dir: &Path) -> Vec<std::path::PathBuf> {
    std::fs::read_dir(dir)
        .expect("the cache folder")
        .flat_map(|entry| {
            let path = entry.expect("an entry").path();
            std::fs::read_dir(path)
                .into_iter()
                .flatten()
                .map(|shard| shard.expect("a shard entry").path())
                .filter(|path| path.extension().is_some_and(|ext| ext == "bin"))
        })
        .collect()
}

#[test]
fn duplication_reports_match_after_a_source_edit_and_a_truncated_shard() {
    let project = tempfile::tempdir().expect("temp dir");
    let root = project.path();
    std::fs::write(
        root.join(".fallowrc.json"),
        r#"{"duplication":{"minTokens":10,"minCorpusSizeForTokenCache":0}}"#,
    )
    .expect("config");
    for name in ["a.ts", "b.ts"] {
        std::fs::write(root.join(name), FUNCTION).expect("write copy");
    }

    let reports = |cached: bool| {
        ["json", "human"].map(|format| {
            let mut args = vec!["duplication", "--quiet", "--format", format];
            if !cached {
                args.push("--no-cache");
            }
            let output = run_fallow_raw_in_dir(root, &args);
            assert!(matches!(output.code, 0 | 1), "{}", output.stderr);
            if format == "json" {
                canonical_report(&output)
            } else {
                output.stdout
            }
        })
    };
    let copies = reports(false);
    assert!(copies[1].contains("b.ts"), "{copies:?}");
    assert_eq!(reports(true), copies);
    assert_eq!(reports(true), copies);
    let shards = cache_files(&root.join(".fallow/cache"));
    assert!(!shards.is_empty());
    for shard in shards {
        std::fs::write(shard, b"partial").expect("truncate shard");
    }
    assert_eq!(reports(true), copies);
    std::fs::write(
        root.join("b.ts"),
        "export const sum = (x: number, y: number) => x + y;",
    )
    .expect("edit copy");
    let edited = reports(false);
    assert_ne!(copies, edited);
    assert_eq!(reports(true), edited);
    assert_eq!(reports(true), edited);
}

#[test]
fn a_duplication_run_names_the_files_that_it_cannot_read_or_parse() {
    let project = tempfile::tempdir().expect("temp dir");
    let root = project.path();
    let write = |file: &str, content: &[u8]| {
        std::fs::write(root.join(file), content).expect("write fixture");
    };
    write("package.json", br#"{"name":"app","main":"index.ts"}"#);
    // Each run uses the token cache.
    write(
        ".fallowrc.json",
        br#"{"duplication":{"minTokens":10,"minCorpusSizeForTokenCache":1}}"#,
    );
    write("index.ts", FUNCTION.as_bytes());
    // The parser recovers from the first error and gives tokens, so the cache
    // stores that file. It leaves out a file without tokens.
    write(
        "partial.ts",
        b"const missing;\nexport const pick = (a, b, c) => [a.x, b.y, c.z].filter((v) => v !== 0);\n",
    );
    write("small.ts", b"const = ;");
    // The first mark is the byte order mark. The second one is a syntax error.
    write(
        "marks.js",
        "\u{feff}\u{feff}#!/usr/bin/env node\nexport {};\n".as_bytes(),
    );
    write("component.vue", b"<script>\nconst = ;\n</script>\n");
    let nested = format!("export const a = {}{};", "[".repeat(1500), "]".repeat(1500));
    write("nested.ts", nested.as_bytes());
    write("unreadable.ts", &[0xff, 0xfe, 0x00]);

    git(root, &["init", "-q"]);
    commit_all(root, "base");
    std::fs::write(root.join("changed.ts"), "export {};\n").expect("write fixture");

    let expected = source_entries(root, &["dead-code", "--no-cache"]);
    assert_eq!(expected.len(), 6, "{expected:?}");

    let clear_cache = || {
        let cache = root.join(".fallow");
        if cache.exists() {
            std::fs::remove_dir_all(cache).expect("clear the cache");
        }
    };
    // An audit has no analysis here that shares the parse.
    let audit: &[&str] = &["audit", "--base", "HEAD", "--only-analyses", "duplication"];
    let duplication: &[&str] = &["duplication", "--fail-on-findings"];
    let selected: &[&str] = &["--only-analyses", "duplication"];
    // A bare run fills the token cache from the parse of the dead-code analysis.
    for runs in [
        [duplication, duplication],
        [selected, duplication],
        [&[], duplication],
        [audit, audit],
    ] {
        clear_cache();
        for args in runs {
            assert_eq!(source_entries(root, args), expected, "{args:?} in {runs:?}");
        }
    }
    let cached = cache_files(&root.join(".fallow/cache"))
        .iter()
        .map(|path| std::fs::read(path).expect("read shard"))
        .any(|file| file.windows(10).any(|bytes| bytes == b"partial.ts"));
    assert!(cached, "the last run took partial.ts from the cache");
    let output = run_fallow_raw_in_dir_with_env(root, duplication, &[("RUST_LOG", "warn")]);
    assert_eq!(output.code, 0, "{}", output.stderr);
    for (_, path) in &expected {
        assert!(output.stderr.contains(path.as_str()), "{}", output.stderr);
    }
}
