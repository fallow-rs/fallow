#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

//! `fallow fix` keeps active loaders when a config callback mutates one
//! property of its config object before returning it.

use std::fs;
use std::path::Path;

use crate::common::{parse_json, run_fallow_in_root};

fn write(path: &Path, contents: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, contents).unwrap();
}

#[test]
fn fix_keeps_the_loaders_of_a_changed_config() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();

    write(
        &root.join("package.json"),
        r#"{
            "name": "changed-config-repro",
            "private": true,
            "devDependencies": {
                "webpack": "5.0.0",
                "css-loader": "7.0.0",
                "left-over": "1.0.0"
            }
        }"#,
    );
    for pkg in ["webpack", "css-loader", "left-over"] {
        write(
            &root.join("node_modules").join(pkg).join("package.json"),
            &format!(r#"{{"name":"{pkg}","version":"1.0.0"}}"#),
        );
    }
    write(
        &root.join("webpack.config.js"),
        r#"module.exports = (env, argv) => {
  const config = {
    entry: "./src/index.js",
    module: {
      rules: [{ test: /\.css$/, use: ["css-loader"] }],
    },
  };
  if (argv.mode === "development") {
    config.devtool = "eval";
  }
  return config;
};
"#,
    );
    write(&root.join("src/index.js"), "console.log('app');\n");

    let preview = run_fallow_in_root(
        "fix",
        root,
        &["--dry-run", "--format", "json", "--quiet", "--no-cache"],
    );
    let mut removed: Vec<String> = parse_json(&preview)["fixes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|fix| fix["type"] == "remove_dependency" && fix["skipped"] != true)
        .map(|fix| fix["package"].as_str().unwrap().to_owned())
        .collect();
    removed.sort();
    assert_eq!(
        removed,
        vec!["left-over".to_owned()],
        "css-loader stays used in the mutated webpack config; only left-over is removed"
    );
}
