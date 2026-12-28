#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

//! `fallow project info --workflow-paths` lists the files that a GitHub
//! Actions path filter misses although the filtered code imports them (#7871).

use std::fs;
use std::path::Path;

use serde_json::{Value, json};
use tempfile::TempDir;

use crate::common::{parse_json, run_fallow_raw};

fn write(root: &Path, path: &str, text: &str) {
    let file = root.join(path);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, text).unwrap();
}

/// A site that imports two shared files, one more shared file only through a
/// type import, and one more from a test, a story, a config and a script.
fn project(filter: &str) -> TempDir {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write(root, "package.json", r#"{"name": "app", "type": "module"}"#);
    write(root, "tsconfig.json", "{}");
    write(
        root,
        "site/worker.ts",
        "import { options } from '../src/lib/options';\n\
         import { theme } from '../src/lib/theme';\n\
         import { protocol } from '../src/lib/protocol';\n\
         import type { Shape } from '../src/lib/shape';\n\
         import { Plain } from '../src/lib/plain-type';\n\
         export const shape: Shape & Plain = { a: options + theme + protocol };\n",
    );
    write(
        root,
        "site/types.ts",
        "import * as space from '../src/lib/namespace-type';\n\
         export { Named } from '../src/lib/named-type';\n\
         export type Alias = space.Space;\n",
    );
    for name in ["Space", "Named"] {
        let file = if name == "Space" {
            "namespace-type"
        } else {
            "named-type"
        };
        write(
            root,
            &format!("src/lib/{file}.ts"),
            &format!("export interface {name} {{ a: number }}\n"),
        );
    }
    write(root, "src/lib/options.ts", "export const options = 1;\n");
    write(root, "src/lib/theme.ts", "export const theme = 1;\n");
    write(
        root,
        "src/lib/protocol.ts",
        "import { deep } from './deep';\nexport const protocol = deep;\n",
    );
    write(root, "src/lib/deep.ts", "export const deep = 1;\n");
    write(
        root,
        "src/lib/shape.ts",
        "export interface Shape { a: number }\n",
    );
    write(
        root,
        "src/lib/plain-type.ts",
        "export interface Plain { a: number }\n",
    );
    write(root, "src/lib/tool.ts", "export const tool = 1;\n");
    for tool in [
        "site/worker.test.ts",
        "site/worker-test.js",
        "site/worker.stories.ts",
        "site/vite.config.ts",
        "site/.storybook/main.ts",
        "site/scripts/build.ts",
    ] {
        let up = "../".repeat(tool.matches('/').count());
        write(
            root,
            tool,
            &format!("import {{ tool }} from '{up}src/lib/tool';\nexport default tool;\n"),
        );
    }
    write(
        root,
        ".github/workflows/deploy.yml",
        &format!("name: Deploy\non:\n  push:\n{filter}jobs: {{}}\n"),
    );
    tmp
}

fn listing(root: &Path) -> Value {
    let output = run_fallow_raw(&[
        "project",
        "info",
        "--workflow-paths",
        "--root",
        root.to_str().unwrap(),
        "--format",
        "json",
        "--quiet",
    ]);
    assert_eq!(output.code, 0, "{}", output.stderr);
    parse_json(&output)["workflow_paths"].clone()
}

#[test]
fn a_filter_with_a_hole_names_the_missed_file_and_its_importer() {
    let tmp = project(
        "    paths:\n      - 'site/**'\n      - 'src/lib/options.ts'\n      - 'src/lib/theme.ts'\n",
    );
    assert_eq!(
        listing(tmp.path()),
        json!({
            "filter_count": 1,
            "gaps": [{
                "workflow": ".github/workflows/deploy.yml",
                "events": ["push"],
                "line": 4,
                "covered_count": 2,
                "missed_count": 1,
                "missed_files": [
                    {"path": "src/lib/protocol.ts", "imported_by": "site/worker.ts"}
                ],
                "transitive_missed_count": 1,
            }],
            "skipped": [],
        })
    );
}

/// Each row changes one part of the filter that has a hole in the test above.
#[test]
fn a_filter_without_a_hole_has_no_gap() {
    let hole = "      - 'site/**'\n      - 'src/lib/options.ts'\n      - 'src/lib/theme.ts'\n";
    for (filter, reason, missed) in [
        (
            format!("    paths:\n{hole}      - 'src/lib/protocol.ts'\n      - 'src/lib/deep.ts'\n"),
            None,
            Value::Null,
        ),
        (
            "    paths:\n      - 'site/**'\n".to_owned(),
            Some("narrow"),
            json!(3),
        ),
        (
            "    paths:\n      - 'site/**'\n      - 'src/lib/*'\n      - '!src/lib/protocol.ts'\n"
                .to_owned(),
            Some("excluded-by-pattern"),
            json!(1),
        ),
        (
            "    paths-ignore:\n      - 'src/lib/protocol.ts'\n".to_owned(),
            Some("excluded-by-pattern"),
            json!(1),
        ),
        (
            format!("    # fallow-ignore-next-line workflow-path-gap\n    paths:\n{hole}"),
            Some("suppressed"),
            Value::Null,
        ),
        (
            format!("    paths:\n{hole}      - 'app/[...slug]/**'\n"),
            Some("unsupported-pattern"),
            Value::Null,
        ),
    ] {
        let tmp = project(&filter);
        let listing = listing(tmp.path());
        assert_eq!(listing["filter_count"], 1, "{filter}");
        assert_eq!(listing["gaps"], json!([]), "{filter}");
        match reason {
            None => assert_eq!(listing["skipped"], json!([]), "{filter}"),
            Some(reason) => {
                assert_eq!(listing["skipped"][0]["reason"], reason, "{filter}");
                assert_eq!(listing["skipped"][0]["missed_count"], missed, "{filter}");
            }
        }
    }
}

/// GitHub reads workflows and paths from the root of the repository.
#[test]
fn a_root_below_the_repository_root_is_an_input_error() {
    let tmp = project("    paths:\n      - 'site/**'\n");
    let init = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(tmp.path())
        .status()
        .unwrap();
    assert!(init.success());
    let site = tmp.path().join("site");
    for (root, code) in [(tmp.path(), 0), (site.as_path(), 2)] {
        let output = run_fallow_raw(&[
            "project",
            "info",
            "--workflow-paths",
            "--root",
            root.to_str().unwrap(),
            "--quiet",
        ]);
        assert_eq!(output.code, code, "{}", output.stderr);
    }
}
