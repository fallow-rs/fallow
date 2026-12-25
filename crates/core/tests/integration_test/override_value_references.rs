//! An override value of the form `$name` takes its version from the
//! declaration of `name` in the root manifest (issue #7394). `pnpm install`
//! stops when that declaration is missing, so the dependency is in use.

use std::fs;

use fallow_config::{FallowConfig, OutputFormat};

fn unused_dependencies(manifest_fields: &str, workspace_yaml: Option<&str>) -> Vec<String> {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path();
    fs::write(
        root.join("package.json"),
        format!(
            r#"{{ "name": "override-references", "private": true, "main": "index.js",
  "dependencies": {{ "debug": "4.3.4", "ms": "2.1.3", "unused": "1.0.0" }}{manifest_fields} }}"#
        ),
    )
    .expect("write package.json");
    if let Some(yaml) = workspace_yaml {
        fs::write(root.join("pnpm-workspace.yaml"), yaml).expect("write pnpm-workspace.yaml");
    }
    fs::write(root.join("index.js"), "import 'debug';\n").expect("write index.js");
    let config = FallowConfig::default().resolve(
        root.to_path_buf(),
        OutputFormat::Human,
        4,
        true,
        true,
        None,
    );
    let results = crate::run(&config).expect("analysis should succeed");
    let mut names: Vec<String> = results
        .unused_dependencies
        .iter()
        .map(|finding| finding.dep.package_name.clone())
        .collect();
    names.sort_unstable();
    names
}

#[test]
fn a_dependency_that_an_override_value_names_is_used() {
    for (manifest_fields, workspace_yaml) in [
        ("", Some("overrides:\n  ms: \"$ms\"\n")),
        (r#", "pnpm": { "overrides": { "ms": "$ms" } }"#, None),
        (r#", "overrides": { "debug": { "ms": "$ms" } }"#, None),
        (r#", "resolutions": { "ms": "$ms" }"#, None),
    ] {
        assert_eq!(
            unused_dependencies(manifest_fields, workspace_yaml),
            ["unused"],
            "{manifest_fields} {workspace_yaml:?}"
        );
    }
}

#[test]
fn an_override_with_its_own_version_uses_no_dependency() {
    assert_eq!(
        unused_dependencies("", Some("overrides:\n  ms: 2.1.3\n")),
        ["ms", "unused"]
    );
}

#[test]
fn an_override_names_the_declaration_in_the_manifest_beside_it() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path();
    fs::create_dir(root.join("app")).expect("create app");
    for (file, text) in [
        (
            "package.json",
            r#"{ "name": "root", "private": true, "main": "index.js", "workspaces": ["app"],
  "dependencies": { "unused": "1.0.0" } }"#,
        ),
        ("index.js", "console.log(1);\n"),
        (
            "app/package.json",
            r#"{ "name": "app", "private": true, "main": "index.js",
  "dependencies": { "ms": "2.1.3" } }"#,
        ),
        ("app/index.js", "console.log(2);\n"),
        ("app/pnpm-workspace.yaml", "overrides:\n  ms: \"$ms\"\n"),
    ] {
        fs::write(root.join(file), text).expect("write project file");
    }
    let config = FallowConfig::default().resolve(
        root.to_path_buf(),
        OutputFormat::Human,
        4,
        true,
        true,
        None,
    );
    let results = crate::run(&config).expect("analysis should succeed");
    let names: Vec<_> = results
        .unused_dependencies
        .iter()
        .map(|finding| finding.dep.package_name.as_str())
        .collect();
    assert_eq!(names, ["unused"]);
}
