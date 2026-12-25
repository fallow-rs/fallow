//! Issue #7373: the resolver reads `paths` and `baseUrl` of `jsconfig.json`.

use std::path::Path;

use fallow_types::results::AnalysisResults;

use super::common::{create_config, create_config_with_cache};

const ALIAS: &str = r#"{ "compilerOptions": { "baseUrl": ".", "paths": { "@/*": ["./src/*"] } } }"#;

fn write_tree(root: &Path, files: &[(&str, &str)]) {
    for (path, content) in files {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("directory");
        std::fs::write(path, content).expect("file");
    }
}

fn unresolved(results: &AnalysisResults) -> Vec<&str> {
    let mut specifiers: Vec<&str> = results
        .unresolved_imports
        .iter()
        .map(|import| import.import.specifier.as_str())
        .collect();
    specifiers.sort_unstable();
    specifiers
}

fn unused_files(results: &AnalysisResults, root: &Path) -> Vec<String> {
    let mut paths: Vec<String> = results
        .unused_files
        .iter()
        .map(|file| {
            let path = file.file.path.strip_prefix(root).expect("path in root");
            path.to_string_lossy().replace('\\', "/")
        })
        .collect();
    paths.sort_unstable();
    paths
}

fn analyze(files: &[(&str, &str)]) -> (Vec<String>, Vec<String>) {
    let temp = tempfile::tempdir().expect("temp dir");
    let root = dunce::canonicalize(temp.path()).expect("canonical root");
    write_tree(&root, files);
    let results = crate::run(&create_config(root.clone())).expect("analysis succeeds");
    let missing = unresolved(&results).into_iter().map(str::to_owned);
    (missing.collect(), unused_files(&results, &root))
}

const MANIFEST: (&str, &str) = (
    "package.json",
    r#"{ "name": "a", "private": true, "main": "src/index.js" }"#,
);

#[test]
fn jsconfig_paths_resolve_and_a_missing_target_stays_reported() {
    let (missing, unused) = analyze(&[
        MANIFEST,
        ("jsconfig.json", ALIAS),
        ("src/index.js", "import '@/common';\nimport '@/gone';\n"),
        ("src/common/index.js", "console.log(1);\n"),
        ("src/dead.js", "console.log(2);\n"),
    ]);
    assert_eq!(missing, ["@/gone"]);
    assert_eq!(unused, ["src/dead.js"]);
}

/// `paths` has priority over `node_modules`, and an alias can look like a
/// package name.
#[test]
fn jsconfig_paths_win_over_an_installed_package() {
    let (missing, unused) = analyze(&[
        MANIFEST,
        (
            "jsconfig.json",
            r#"{ "compilerOptions": { "paths": { "widgets": ["./src/widgets.js"] } } }"#,
        ),
        ("src/index.js", "import 'widgets';\n"),
        ("src/widgets.js", "console.log(1);\n"),
        (
            "node_modules/widgets/package.json",
            r#"{ "name": "widgets", "main": "index.js" }"#,
        ),
        ("node_modules/widgets/index.js", ""),
    ]);
    assert_eq!((missing, unused), (Vec::new(), Vec::new()));
}

#[test]
fn tsconfig_has_priority_over_a_jsconfig_in_the_same_directory() {
    let (missing, unused) = analyze(&[
        MANIFEST,
        ("jsconfig.json", ALIAS),
        (
            "tsconfig.json",
            r#"{ "compilerOptions": { "allowJs": true, "paths": { "@/*": ["./lib/*"] } } }"#,
        ),
        ("src/index.js", "import '@/common';\n"),
        ("src/common.js", "console.log(1);\n"),
        ("lib/common.js", "console.log(2);\n"),
    ]);
    assert_eq!(missing, Vec::<String>::new());
    assert_eq!(unused, ["src/common.js"]);
}

/// A nested `jsconfig.json` that only tunes the editor does not hide the
/// aliases of the config above it.
#[test]
fn jsconfig_without_resolution_options_keeps_the_tsconfig_above_it() {
    let (missing, unused) = analyze(&[
        MANIFEST,
        (
            "tsconfig.json",
            r#"{ "compilerOptions": { "allowJs": true, "paths": { "@/*": ["./src/*"] } } }"#,
        ),
        (
            "src/jsconfig.json",
            r#"{ "compilerOptions": { "checkJs": true } }"#,
        ),
        ("src/index.js", "import '@/common';\n"),
        ("src/common.js", "console.log(1);\n"),
    ]);
    assert_eq!((missing, unused), (Vec::new(), Vec::new()));
}

/// `rootDirs` has no alias fallback, so only the resolver can apply it.
#[test]
fn nested_jsconfig_without_resolution_options_keeps_root_dirs_above_it() {
    for jsconfig in [r#"{ "compilerOptions": { "checkJs": true } }"#, "{ broken"] {
        let (missing, unused) = analyze(&[
            (
                "package.json",
                r#"{ "name": "a", "private": true, "main": "app/a.js" }"#,
            ),
            (
                "tsconfig.json",
                r#"{ "compilerOptions": { "allowJs": true, "rootDirs": ["./app", "./gen"] } }"#,
            ),
            ("app/jsconfig.json", jsconfig),
            ("app/a.js", "import './x';\nimport './gone';\n"),
            ("gen/x.js", "console.log(1);\n"),
        ]);
        assert_eq!(missing, ["./gone"], "{jsconfig}");
        assert_eq!(unused, Vec::<String>::new(), "{jsconfig}");
    }
}

/// A package without its own `tsconfig.json` keeps the monorepo config above
/// the analysed root.
#[test]
fn jsconfig_without_resolution_options_keeps_the_tsconfig_above_the_root() {
    let temp = tempfile::tempdir().expect("temp dir");
    let repo = dunce::canonicalize(temp.path()).expect("canonical root");
    write_tree(
        &repo,
        &[
            (
                "tsconfig.json",
                r#"{ "compilerOptions": { "allowJs": true, "rootDirs": ["./pkg/src", "./pkg/gen"] } }"#,
            ),
            ("pkg/package.json", MANIFEST.1),
            (
                "pkg/jsconfig.json",
                r#"{ "compilerOptions": { "checkJs": true } }"#,
            ),
            ("pkg/src/index.js", "import './x';\n"),
            ("pkg/gen/x.js", "console.log(1);\n"),
        ],
    );
    let root = repo.join("pkg");
    let results = crate::run(&create_config(root.clone())).expect("analysis succeeds");
    assert_eq!(unresolved(&results), Vec::<&str>::new());
    assert_eq!(unused_files(&results, &root), Vec::<String>::new());
}

/// A `jsconfig.json` with a broken `extends` still gives its own aliases, and
/// relative imports still resolve.
#[test]
fn jsconfig_with_a_missing_extends_target_keeps_its_own_paths() {
    let (missing, unused) = analyze(&[
        MANIFEST,
        (
            "jsconfig.json",
            r#"{ "extends": "./gone.json", "compilerOptions": { "paths": { "@/*": ["./src/*"] } } }"#,
        ),
        ("src/index.js", "import '@/common';\nimport './near';\n"),
        ("src/common.js", "console.log(1);\n"),
        ("src/near.js", "console.log(2);\n"),
    ]);
    assert_eq!((missing, unused), (Vec::new(), Vec::new()));
}

#[test]
fn a_new_or_edited_jsconfig_refuses_the_graph_cache() {
    let temp = tempfile::tempdir().expect("temp dir");
    let root = dunce::canonicalize(temp.path())
        .expect("canonical root")
        .join("project");
    write_tree(
        &root,
        &[
            MANIFEST,
            ("src/index.js", "import '@/common';\n"),
            ("src/common.js", "console.log(1);\n"),
        ],
    );
    let config = create_config_with_cache(root.clone(), temp.path().join("cache"));
    let run = || {
        let results = crate::run(&config).expect("analysis succeeds");
        unresolved(&results).len()
    };
    assert_eq!(run(), 1);
    write_tree(&root, &[("jsconfig.json", ALIAS)]);
    assert_eq!(run(), 0);
    write_tree(
        &root,
        &[("jsconfig.json", &ALIAS.replace("./src/", "./lib/"))],
    );
    assert_eq!(run(), 1);
}
