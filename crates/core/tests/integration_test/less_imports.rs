use super::common::create_config;

/// Less imports without extensions, with options, with variables, and with
/// `optional` follow Less lookup rules (issue #7332).
#[test]
fn less_imports_follow_extensions_options_variables_and_optional() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    let write = |path: &str, contents: &str| {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("create dir");
        std::fs::write(path, contents).expect("write file");
    };

    write(
        "package.json",
        r#"{
  "name": "less-repro",
  "private": true,
  "main": "src/index.ts",
  "devDependencies": { "less": "^4.0.0" }
}"#,
    );
    write("src/index.ts", "import './a.less';\n");
    write(
        "src/a.less",
        r#"@import "mixins";
@import "fallback_css";
@import (reference) "./ref.less";
@import (css) url("./plain.css");
@import "@{theme}/vars.less";
@import (reference) "./missing.less";
@import (optional) "./optional_missing.less";
@import (optional) "./optional_existing.less";
@import (optional) "./optional_missing.css";
@import (optional, css) "./optional_css_opt.less";
@import (optional, less) "./optional_forced_less.css";
@import "partial";
"#,
    );
    write("src/mixins.less", ".m { color: red; }\n");
    write("src/fallback_css.css", ".f { color: blue; }\n");
    write("src/ref.less", ".r { color: green; }\n");
    write("src/plain.css", ".p { color: black; }\n");
    write("src/optional_existing.less", ".o { color: gray; }\n");
    write("src/_partial.less", ".partial { color: purple; }\n");

    let results = crate::run(&create_config(root.to_path_buf())).expect("analysis should succeed");

    let mut unused_files: Vec<String> = results
        .unused_files
        .iter()
        .map(|f| {
            f.file
                .path
                .strip_prefix(root)
                .unwrap_or(&f.file.path)
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    unused_files.sort_unstable();
    assert_eq!(
        unused_files,
        vec!["src/_partial.less"],
        "only _partial.less should be unused (Less has no partials)"
    );

    assert!(
        results.unlisted_dependencies.is_empty(),
        "variable path @{{theme}}/vars.less must not be reported as unlisted dependency: {:?}",
        results.unlisted_dependencies
    );

    let mut unresolved: Vec<String> = results
        .unresolved_imports
        .iter()
        .map(|u| u.import.specifier.clone())
        .collect();
    unresolved.sort_unstable();
    assert_eq!(
        unresolved,
        vec![
            "./missing.less",
            "./optional_css_opt.less",
            "./optional_missing.css",
            "./partial",
        ],
        "unexpected unresolved imports"
    );
}

/// Installed npm packages imported via `.less` paths from JS or Less are
/// credited as used dependencies rather than reported as unused.
#[test]
fn installed_less_package_imports_credit_dependencies() {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    let write = |path: &str, contents: &str| {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("create dir");
        std::fs::write(path, contents).expect("write file");
    };

    write(
        "package.json",
        r#"{
  "name": "less-pkg-repro",
  "private": true,
  "main": "src/index.ts",
  "dependencies": {
    "antd": "^5.0.0",
    "theme-lib": "^1.0.0"
  }
}"#,
    );
    write(
        "node_modules/antd/package.json",
        r#"{ "name": "antd", "version": "5.0.0" }"#,
    );
    write(
        "node_modules/antd/dist/antd.less",
        ".ant-btn { color: blue; }\n",
    );
    write(
        "node_modules/theme-lib/package.json",
        r#"{ "name": "theme-lib", "version": "1.0.0" }"#,
    );
    write(
        "node_modules/theme-lib/dist/theme.less",
        ".theme { color: green; }\n",
    );
    write(
        "src/index.ts",
        "import 'antd/dist/antd.less';\nimport './app.less';\n",
    );
    write("src/app.less", "@import \"~theme-lib/dist/theme.less\";\n");

    let results = crate::run(&create_config(root.to_path_buf())).expect("analysis should succeed");
    let unused_deps: Vec<&str> = results
        .unused_dependencies
        .iter()
        .map(|d| d.dep.package_name.as_str())
        .collect();
    assert!(
        unused_deps.is_empty(),
        "installed .less packages must be credited as used: {unused_deps:?}"
    );
}
