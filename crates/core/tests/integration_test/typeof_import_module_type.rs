//! `typeof import("./a")` without a qualifier gives the type of the whole
//! module, so it credits the exports that the code can read (issue #7392).

use super::common::{create_config, fixture_path};

/// Each module of the fixture exports `used`, `read`, `unread` and a default.
#[test]
fn typeof_import_credits_the_exports_that_the_code_can_read() {
    let config = create_config(fixture_path("typeof-import-module-type"));
    let results = crate::run(&config).expect("analysis should succeed");
    let unused_files: Vec<_> = results.unused_files.iter().map(|f| &f.file.path).collect();
    assert!(unused_files.is_empty(), "{unused_files:?}");

    let unused = |module: &str| {
        let mut names: Vec<&str> = results
            .unused_exports
            .iter()
            .filter(|finding| {
                finding
                    .export
                    .path
                    .file_stem()
                    .is_some_and(|stem| stem == module)
            })
            .map(|finding| finding.export.export_name.as_str())
            .collect();
        names.sort_unstable();
        names
    };
    for module in ["bare", "pick", "keyof", "generic", "globalBare"] {
        assert!(
            unused(module).is_empty(),
            "`{module}` hands the module type on: {:?}",
            unused(module)
        );
    }
    assert_eq!(unused("union"), ["default", "unread"]);
    for module in ["key", "binding", "cast", "destructured", "mockRead"] {
        assert_eq!(unused(module), ["default", "unread", "used"], "{module}");
    }
    for module in ["ambient", "globalKey", "mockSpread"] {
        assert_eq!(
            unused(module),
            ["default", "read", "unread", "used"],
            "`{module}` names no export that the code reads"
        );
    }
}
