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

/// JSDoc `typeof import("./a.js")` in a JavaScript file credits every export
/// of `a.js`, while `.read` and `["read"]` credit only `read` (issue #7664).
#[test]
fn jsdoc_typeof_import_credits_module_exports() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let root = dir.path();
    std::fs::write(
        root.join("package.json"),
        r#"{"name":"jsdoc-typeof-import","type":"module","main":"index.js"}"#,
    )
    .expect("write package.json");
    let exports_src = "export const read = 1;\nexport const unread = 2;\nexport default 3;\n";
    for name in ["whole.js", "named.js", "indexed.js"] {
        std::fs::write(root.join(name), exports_src).expect("write module");
    }
    std::fs::write(
        root.join("index.js"),
        "/** @type {typeof import(\"./whole.js\")} */\n\
         let whole;\n\
         /** @type {typeof import(\"./named.js\").read} */\n\
         let named;\n\
         /** @type {(typeof import(\"./indexed.js\"))[\"read\"]} */\n\
         let indexed;\n\
         console.log(whole, named, indexed);\n",
    )
    .expect("write index.js");

    let config = create_config(root.to_path_buf());
    let results = crate::run(&config).expect("analysis should succeed");
    assert!(
        results.unused_files.is_empty(),
        "unexpected unused files: {:?}",
        results.unused_files
    );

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
    assert!(
        unused("whole").is_empty(),
        "JSDoc typeof import() should credit every export: {:?}",
        unused("whole")
    );
    assert_eq!(unused("named"), ["default", "unread"]);
    assert_eq!(unused("indexed"), ["default", "unread"]);
}
