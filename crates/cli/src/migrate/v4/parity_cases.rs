//! One project per file. Omit the preserve result when both modes are identical.

use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};

pub(super) fn migration_dir() -> PathBuf {
    PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("src/migrate/v4")
}

pub(super) fn check(assert_plan: impl Fn(&Path, bool, &Value, &str)) {
    let dir = migration_dir().join("parity");
    let mut cases: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    cases.sort();
    assert!(!cases.is_empty());
    for path in cases {
        let case: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let project = tempfile::tempdir().unwrap();
        for (name, contents) in case["files"].as_object().unwrap() {
            let path = project.path().join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, contents.as_str().unwrap()).unwrap();
        }
        let root = project.path().join(case["root"].as_str().unwrap_or("."));
        for mode in ["default", "preserve"] {
            let expected = case.get(mode).unwrap_or_else(|| &case["default"]);
            assert_plan(
                &root,
                mode == "preserve",
                expected,
                &format!("{} {mode}", path.display()),
            );
        }
    }
}
