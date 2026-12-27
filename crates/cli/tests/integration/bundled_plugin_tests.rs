//! Bundled definitions must work without plugin files in the project.

use crate::common::{
    copy_fixture, parse_analysis, parse_json, run_fallow_in_root, run_fallow_raw_in_dir_with_env,
};
use std::fs;
use std::path::{Path, PathBuf};

#[test]
fn bundled_plugins_match_the_public_schema() {
    let repo = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("../..");
    let mut schema: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(repo.join("plugin-schema.json")).unwrap())
            .unwrap();
    // Reject misspelled keys even where the public schema permits extensions.
    schema["additionalProperties"] = false.into();
    let validator = jsonschema::validator_for(&schema).unwrap();
    let dir = repo.join("crates/core/src/plugins/bundled");
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|ext| ext == "json") {
            let value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
            if let Err(error) = validator.validate(&value) {
                panic!("{}: {error}", path.display());
            }
        }
    }
}

fn unused(root: &Path) -> (Vec<String>, Vec<String>, String) {
    let output = run_fallow_raw_in_dir_with_env(
        root,
        &[
            "dead-code",
            "--format",
            "json",
            "--no-cache",
            "--report-only",
        ],
        &[("RUST_LOG", "warn")],
    );
    assert_eq!(output.code, 0, "{}", output.stderr);
    let report = parse_analysis(&output);
    let values = |key: &str, field: &str| {
        report[key]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item[field].as_str().unwrap().to_owned())
            .collect()
    };
    (
        values("unused_files", "path"),
        values("unused_dev_dependencies", "package_name"),
        output.stderr,
    )
}

#[test]
fn bundled_plugin_credits_only_grunt_and_its_config() {
    let fixture = copy_fixture("bundled-plugins/grunt");
    let root = fixture.path();
    let info = run_fallow_in_root(
        "project info",
        root,
        &["--plugins", "--format", "json", "--quiet"],
    );
    assert_eq!(info.code, 0, "{}", info.stderr);
    assert!(
        parse_json(&info)["plugins"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["name"] == "grunt")
    );
    let (files, dependencies, stderr) = unused(root);
    assert_eq!(files, ["unused.js"]);
    assert_eq!(dependencies, ["unused-tool"]);
    assert!(!stderr.contains("replaces the bundled plugin"));
}

#[test]
fn bundled_plugin_credits_other_gruntfile_names() {
    for name in [
        "gruntfile.js",
        "Gruntfile.cjs",
        "gruntfile.cjs",
        "Gruntfile.coffee",
        "gruntfile.coffee",
    ] {
        let fixture = copy_fixture("bundled-plugins/grunt");
        let root = fixture.path();
        fs::rename(root.join("Gruntfile.js"), root.join("original")).unwrap();
        fs::rename(root.join("original"), root.join(name)).unwrap();
        let (files, dependencies, _) = unused(root);
        assert_eq!(files, ["unused.js"], "{name}");
        assert_eq!(dependencies, ["unused-tool"], "{name}");
    }
}

#[test]
fn external_plugin_replaces_the_bundled_rules() {
    let fixture = copy_fixture("bundled-plugins/grunt");
    let root = fixture.path();
    fs::write(
        root.join("fallow-plugin-grunt.json"),
        r#"{"name":"grunt","enablers":["grunt"],"entryPoints":["unused.js"]}"#,
    )
    .unwrap();
    let (files, dependencies, stderr) = unused(root);
    assert_eq!(files, ["Gruntfile.js"]);
    assert_eq!(dependencies, ["grunt", "unused-tool"]);
    assert_eq!(
        stderr
            .matches("external plugin 'grunt' replaces the bundled plugin")
            .count(),
        1,
        "{stderr}"
    );
}
