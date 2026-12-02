//! The root plugin run resolves config files in parallel and merges the
//! results in a fixed order: the order of the active plugins, then the
//! order of the discovered files, then the order of the filesystem configs.

use std::path::{Path, PathBuf};

use fallow_config::PackageJson;

use super::PluginRegistry;

fn write(root: &Path, rel: &str, source: &str) -> PathBuf {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    std::fs::write(&path, source).expect("write");
    path
}

#[test]
#[cfg_attr(miri, ignore = "tempdir is blocked by Miri isolation")]
fn root_run_merges_configs_in_plugin_and_file_order() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write(
        root,
        "package.json",
        r#"{ "devDependencies": { "vite": "1", "@babel/core": "1" } }"#,
    );
    // The first config is much larger than the others, so its parse ends
    // last. A merge in the order of completion puts its import last.
    let padding = "const unused = [1, 2, 3].map((n) => n * 2);\n".repeat(2_000);
    let mut discovered = Vec::new();
    for name in ["a", "b", "c", "d"] {
        let body = if name == "a" { padding.as_str() } else { "" };
        discovered.push(write(
            root,
            &format!("packages/{name}/vite.config.ts"),
            &format!(
                "import x from 'dep-vite-{name}';\n{body}export default {{ plugins: [x()] }};"
            ),
        ));
    }
    write(root, ".babelrc", r#"{ "presets": ["dep-babel-rc"] }"#);
    write(
        root,
        ".babelrc.json",
        r#"{ "presets": ["dep-babel-rc-json"] }"#,
    );

    let pkg = PackageJson::load(&root.join("package.json")).expect("package.json");
    let result = PluginRegistry::default().run(&pkg, root, &discovered);

    let order: Vec<&str> = result
        .referenced_dependencies
        .iter()
        .map(String::as_str)
        .filter(|dep| dep.starts_with("dep-") || dep.starts_with("babel-preset-dep-"))
        .collect();
    assert_eq!(
        order,
        [
            "dep-vite-a",
            "dep-vite-b",
            "dep-vite-c",
            "dep-vite-d",
            "babel-preset-dep-babel-rc",
            "babel-preset-dep-babel-rc-json",
        ],
        "configs merge in plugin order, then file order"
    );
}
