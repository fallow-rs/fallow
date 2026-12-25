#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests and benches use unwrap and expect to keep fixture setup concise"
)]

//! `fallow fix` keeps `@sveltejs/kit` when source files import its virtual
//! modules (`$app/*`, `./$types`), also in a project without
//! `svelte.config.js`. A removal breaks those imports (issue #5019).

use std::fs;
use std::path::Path;

use crate::common::{fixture_path, parse_json, run_fallow_in_root};

fn copy_dir_recursive(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).unwrap();
    for entry in fs::read_dir(src).unwrap() {
        let entry = entry.unwrap();
        if entry.file_name() == ".fallow" {
            continue;
        }
        let target = dst.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir_recursive(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

#[test]
fn fix_does_not_remove_kit_that_virtual_modules_use() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    copy_dir_recursive(&fixture_path("sveltekit-project"), root);
    for pkg in ["svelte", "@sveltejs/kit"] {
        let dir = root.join("node_modules").join(pkg);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("package.json"), format!(r#"{{"name":"{pkg}"}}"#)).unwrap();
    }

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
        vec![
            "@sveltejs/adapter-auto".to_owned(),
            "@sveltejs/vite-plugin-svelte".to_owned(),
        ],
        "the $app and ./$types imports use @sveltejs/kit; only the config-only packages go"
    );
}
