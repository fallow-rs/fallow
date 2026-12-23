use std::path::Path;

use super::common::create_config;

fn write(root: &Path, path: &str, contents: &str) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("directory");
    std::fs::write(path, contents).expect("file");
}

fn write_less_project(root: &Path) {
    let write = |path: &str, contents: &str| write(root, path, contents);
    write(
        "package.json",
        r#"{"name":"root","private":true,"main":"src/index.ts",
            "dependencies":{"kit":"1","fields":"1","sass-fields":"1","optional-kit":"1","css-kit":"1","unused-kit":"1"}}"#,
    );
    write("src/index.ts", "import './a.less';\nimport './b.scss';\n");
    write(
        "src/a.less",
        r#"@import "mixins";
@import (reference) "sub/ref.less";
@import (css) url("./plain.css");
@import "only-css";
@import "kit/theme";
@import "fields";
@import "@{theme}/vars.less";
@import (optional) "./local-overrides";
@import (optional) "./not-there";
@import (optional) "./optional-script.less";
@import (optional) "optional-kit/theme";
@import (optional) "@acme/not-installed/theme";
@import "./kit/theme";
@import (reference) "./missing.less";
@import (css) "./css-kit/theme";
@import (css, optional) "./missing-css";
@import "@{theme}/twin";
@import "/src/@{theme}/root";
@import "partial";
@import "script";
"#,
    );
    write("src/b.scss", "@use \"sass-fields\";\n");
    for file in [
        "src/mixins.less",
        "src/mixins.css",
        "src/mixins.ts",
        "src/sub/ref.less",
        "src/plain.css",
        "src/only-css.css",
        "src/dark/vars.less",
        "src/dark/other.less",
        "src/dark/twin.less",
        "src/dark/twin.css",
        "src/light/twin.css",
        "src/dark/root.less",
        "src/local-overrides.less",
        "src/_partial.less",
        "src/local-overrides.css",
        "src/optional-script.less.ts",
        "src/script.ts",
        "node_modules/kit/theme.less",
        "node_modules/css-kit/theme.css",
        "node_modules/optional-kit/theme.less",
        "node_modules/fields/dist/main.less",
        "node_modules/sass-fields/dist/main.scss",
    ] {
        write(file, "\n");
    }
    write("node_modules/kit/package.json", r#"{"name":"kit"}"#);
    write("node_modules/css-kit/package.json", r#"{"name":"css-kit"}"#);
    write(
        "node_modules/fields/package.json",
        r#"{"name":"fields","less":"./dist/main.less"}"#,
    );
    write(
        "node_modules/sass-fields/package.json",
        r#"{"name":"sass-fields","sass":"./dist/main.scss"}"#,
    );
}

/// A bundler reads the file next to a Less stylesheet first and a package next.
/// Less adds `.less`, the Less plugin of the bundler then adds `.css`, and Less has
/// no partials. Less leaves an import with a `.css` path or the `css` option for
/// the CSS step, which does not know the `optional` option.
#[test]
fn less_imports_load_the_files_that_less_selects() {
    let project = tempfile::tempdir().expect("project");
    write_less_project(project.path());

    let root = project.path().to_path_buf();
    let results = crate::run(&create_config(root.clone())).expect("analysis");

    let mut unused: Vec<_> = results
        .unused_files
        .iter()
        .filter_map(|issue| issue.file.path.strip_prefix(root.join("src")).ok())
        .map(|path| path.to_string_lossy().replace('\\', "/"))
        .collect();
    unused.sort();
    assert_eq!(
        unused,
        [
            "_partial.less",
            "dark/other.less",
            "dark/twin.css",
            "local-overrides.css",
            "mixins.css",
            "mixins.ts",
            "optional-script.less.ts",
            "script.ts",
        ]
    );
    let mut unresolved: Vec<_> = results
        .unresolved_imports
        .iter()
        .map(|issue| issue.import.specifier.as_str())
        .collect();
    unresolved.sort_unstable();
    assert_eq!(
        unresolved,
        [
            "./kit/theme",
            "./missing-css",
            "./missing.less",
            "./partial",
            "./script"
        ]
    );
    let dependencies: Vec<_> = results
        .unused_dependencies
        .iter()
        .map(|issue| issue.dep.package_name.as_str())
        .collect();
    assert_eq!(dependencies, ["unused-kit"]);
    assert!(results.unlisted_dependencies.is_empty());
}

/// Sass reads the `sass` and `style` fields of a package before `main`. It loads
/// the `main` file only when that file is a stylesheet.
#[test]
fn a_sass_import_reads_the_main_field_of_a_package_last() {
    for (fields, is_resolved) in [
        (r#""main":"./c.scss""#, true),
        (r#""main":"./index.js""#, false),
    ] {
        let project = tempfile::tempdir().expect("project");
        let write = |path: &str, contents: &str| write(project.path(), path, contents);
        write(
            "package.json",
            r#"{"name":"app","main":"src/index.ts","dependencies":{"kit":"1"}}"#,
        );
        write("src/index.ts", "import './a.scss';\n");
        write("src/a.scss", "@use 'kit';\n");
        write(
            "node_modules/kit/package.json",
            &format!(r#"{{"name":"kit",{fields}}}"#),
        );
        write("node_modules/kit/c.scss", "a { color: red }\n");
        write("node_modules/kit/index.js", "\n");

        let results = crate::run(&create_config(project.path().to_path_buf())).expect("analysis");

        assert_eq!(
            results.unresolved_imports.is_empty(),
            is_resolved,
            "{fields}"
        );
    }
}
