//! `fallow mutation laws` and `fallow mutation claims` run project code, so
//! `--plan`, which promises to run none, refuses them before any call.

use std::fs;

use super::common::{parse_json, run_fallow_in_root};

#[test]
fn plan_refuses_the_subcommands_that_run_project_code() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    fs::write(
        root.join("package.json"),
        r#"{"name":"p","private":true,"type":"module"}"#,
    )
    .expect("package.json");
    fs::create_dir_all(root.join("src")).expect("src");
    fs::write(
        root.join("src/mark.mjs"),
        "import { writeFileSync } from \"node:fs\";\nwriteFileSync(new URL(\"../ran\", import.meta.url), \"\");\nexport const same = (value) => value;\n",
    )
    .expect("mark.mjs");
    fs::write(
        root.join("laws.json"),
        r#"{"schema_version":"1","laws":[{"id":"same","target":{"file":"src/mark.mjs","export":"same"},"predicate":{"kind":"idempotent"},"cases":[{"id":"one","args":[1]}],"calibration":{"case":{"id":"two","args":[2]},"wrong":3}}]}"#,
    )
    .expect("laws.json");
    for args in [
        ["--plan", "laws", "--laws", "laws.json"],
        ["--plan", "claims", "--claims", "laws.json"],
    ] {
        let mut flags = args.to_vec();
        flags.extend(["--format", "json", "--quiet"]);
        let output = run_fallow_in_root("mutation", root, &flags);
        assert_eq!(output.code, 2, "{} {}", output.stdout, output.stderr);
        let error = parse_json(&output);
        assert!(
            error["message"]
                .as_str()
                .is_some_and(|message| message.contains("--plan")),
            "{error}"
        );
    }
    assert!(!root.join("ran").exists());
}
