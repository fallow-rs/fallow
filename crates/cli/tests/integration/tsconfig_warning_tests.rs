//! A tsconfig file that does not load gives one warning for each run, with a
//! cold cache, with a warm cache and without a cache.
//!
//! A production run starts a second analysis that looks for test files that
//! import an export. The warnings of that analysis do not reach stderr.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

use crate::common::fallow_command;

const WARNING: &str = "tsconfig chain not fully loaded";

#[test]
fn a_production_run_warns_once_about_a_tsconfig_with_and_without_a_cache() {
    let project = tempfile::tempdir().expect("temp project");
    let cache = tempfile::tempdir().expect("temp cache");
    let root = project.path();
    std::fs::create_dir(root.join("src")).expect("src dir");
    for (path, content) in [
        (
            "package.json",
            r#"{"name":"app","private":true,"main":"src/index.ts"}"#,
        ),
        (
            "tsconfig.json",
            r#"{"extends":"./missing.json","include":["src"]}"#,
        ),
        ("src/index.ts", "import { used } from './a';\nused();\n"),
        (
            "src/a.ts",
            "export const used = () => 1;\nexport const onlyTest = () => 2;\n",
        ),
        (
            "src/a.test.ts",
            "import { onlyTest } from './a';\nonlyTest();\n",
        ),
    ] {
        std::fs::write(root.join(path), content).expect("write project file");
    }

    for (run, extra) in [
        ("cold", None),
        ("warm", None),
        ("no cache", Some("--no-cache")),
    ] {
        let output = fallow_command()
            .env_remove("RUST_LOG")
            .env("FALLOW_CACHE_DIR", cache.path())
            .args(["dead-code", "--production", "--format", "json", "--root"])
            .arg(root)
            .args(extra)
            .output()
            .expect("run fallow");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(stderr.matches(WARNING).count(), 1, "{run} run: {stderr}");
    }
}
