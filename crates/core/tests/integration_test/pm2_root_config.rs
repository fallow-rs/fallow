//! A PM2 config file at the project root is used when only a workspace
//! package declares `pm2` (issue #6323).

use std::path::Path;

use super::common::create_config;

fn write(root: &Path, rel: &str, contents: &str) {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().expect("parent dir")).expect("create dir");
    std::fs::write(path, contents).expect("write file");
}

#[test]
fn workspace_pm2_dependency_credits_root_ecosystem_config() {
    let tmp = tempfile::tempdir().expect("temp dir");
    let root = tmp.path().canonicalize().expect("canonical root");
    let config_source = "module.exports = { apps: [{ name: \"a\", script: \"cli.js\" }] };";
    write(
        &root,
        "package.json",
        r#"{"name":"root","private":true,"workspaces":["api","web"]}"#,
    );
    write(
        &root,
        "api/package.json",
        r#"{"name":"api","dependencies":{"pm2":"5.0.0"}}"#,
    );
    write(&root, "api/index.js", "export const x = 1;");
    write(&root, "web/package.json", r#"{"name":"web"}"#);
    write(&root, "web/index.js", "export const y = 1;");
    write(&root, "ecosystem.config.cjs", config_source);
    write(&root, "web/ecosystem.config.cjs", config_source);

    let results = fallow_core::analyze(&create_config(root.clone())).expect("analysis");
    let unused: Vec<String> = results
        .unused_files
        .iter()
        .map(|f| {
            f.file
                .path
                .strip_prefix(&root)
                .unwrap_or(&f.file.path)
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();

    assert!(
        !unused.contains(&"ecosystem.config.cjs".to_string()),
        "the root PM2 config must be used: {unused:?}"
    );
    assert!(
        unused.contains(&"web/ecosystem.config.cjs".to_string()),
        "a config in a workspace without pm2 must stay unused: {unused:?}"
    );
}
