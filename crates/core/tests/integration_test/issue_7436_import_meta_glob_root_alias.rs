//! Vite accepts an `import.meta.glob` pattern that starts with `/` or with a
//! path alias (issue #7436).

use std::path::Path;

use super::common::create_config;

/// The unused files and exports of a Vite project at `root`, whose
/// `src/main.ts` has the source `main`.
fn findings(root: &Path, main: &str) -> Vec<String> {
    let write = |file: &str, text: &str| {
        let path = root.join(file);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("dir");
        std::fs::write(path, text).expect("file");
    };
    write("src/main.ts", main);
    for name in ["a.mocks", "skip.mocks", "[id]/b.mocks"] {
        write(
            &format!("src/mods/{name}.ts"),
            "export const handlers = ['a'];\n",
        );
    }
    write("src/index.html", "");
    write(
        "index.html",
        "<script type=\"module\" src=\"/src/main.ts\"></script>\n",
    );
    let config = create_config(root.to_path_buf());
    let results = crate::run(&config).expect("analysis should succeed");
    let relative = |path: &Path| {
        path.strip_prefix(root)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/")
    };
    let mut findings: Vec<String> = results
        .unused_files
        .iter()
        .map(|finding| relative(&finding.file.path))
        .chain(results.unused_exports.iter().map(|finding| {
            format!(
                "{}:{}",
                relative(&finding.export.path),
                finding.export.export_name
            )
        }))
        .collect();
    findings.sort();
    findings
}

const PACKAGE: &str =
    r#"{"name":"app","private":true,"type":"module","devDependencies":{"vite":"^8.0.0"}}"#;
const TSCONFIG: &str = r#"{"compilerOptions":{"paths":{"~/*":["./src/*"]}}}"#;
const VITE_ALIAS: &str = "import { defineConfig } from 'vite'
export default defineConfig({
  resolve: { alias: { '~': new URL('./src', import.meta.url).pathname } },
})
";

fn glob(patterns: &str) -> String {
    format!("console.log(import.meta.glob({patterns}, {{ eager: true, import: 'handlers' }}));\n")
}

#[test]
fn root_and_alias_globs_load_the_same_files_as_a_relative_glob() {
    const ALL: &[&str] = &[];
    const SKIP: &[&str] = &["src/mods/skip.mocks.ts"];
    // Vite rejects a pattern that starts with a name that is not an alias.
    const NO_ALIAS: &[&str] = &[
        "src/mods/[id]/b.mocks.ts",
        "src/mods/a.mocks.ts",
        "src/mods/skip.mocks.ts",
    ];
    for (patterns, unused) in [
        ("'src/**/*.mocks.ts'", NO_ALIAS),
        ("'./**/*.mocks.ts'", ALL),
        ("'/src/**/*.mocks.ts'", ALL),
        ("'~/**/*.mocks.ts'", ALL),
        ("['~/mods/*.mocks.ts', '~/mods/[[]id]/b.mocks.ts']", ALL),
        ("['/src/**/*.mocks.ts', '!/src/mods/skip.mocks.ts']", SKIP),
        ("['/src/mods/**/*.ts', '!**/skip.*']", SKIP),
        ("['~/mods/**/*.ts', '!**/skip.*']", SKIP),
        ("['~/**/*.mocks.ts', '!~/mods/skip.mocks.ts']", SKIP),
        ("['./**/*.mocks.ts', '!/src/mods/skip.*']", SKIP),
        ("['./mods/**/*.mocks.ts', '!~/mods/skip.*']", SKIP),
        ("['/src/**/*.mocks.ts', '!./mods/skip.*']", SKIP),
        ("['~/**/*.mocks.ts', '!/src/mods/skip.*']", SKIP),
    ] {
        for (config, text) in [("tsconfig.json", TSCONFIG), ("vite.config.ts", VITE_ALIAS)] {
            let dir = tempfile::tempdir().expect("tempdir");
            std::fs::write(dir.path().join("package.json"), PACKAGE).expect("package.json");
            std::fs::write(dir.path().join(config), text).expect("config");
            assert_eq!(
                findings(dir.path(), &glob(patterns)),
                unused,
                "{patterns} with {config}"
            );
        }
    }
}

/// `/` is the root of the application of the importer, not the root of the
/// repository.
#[test]
fn root_glob_starts_at_the_workspace_package() {
    let dir = tempfile::tempdir().expect("tempdir");
    let app = dir.path().join("packages/app");
    std::fs::create_dir_all(app.join("src")).expect("app");
    std::fs::create_dir_all(dir.path().join("src")).expect("src");
    for (file, text) in [
        (
            "package.json",
            r#"{"name":"repo","private":true,"workspaces":["packages/*"]}"#,
        ),
        ("src/other.mocks.ts", "export const handlers = [];\n"),
        ("packages/app/package.json", PACKAGE),
    ] {
        std::fs::write(dir.path().join(file), text).expect("file");
    }
    findings(&app, &glob("'/src/**/*.mocks.ts'"));
    let results = crate::run(&create_config(dir.path().to_path_buf())).expect("analysis");
    let unused: Vec<_> = results
        .unused_files
        .iter()
        .map(|finding| finding.file.path.file_name().expect("name").to_owned())
        .collect();
    assert_eq!(unused, ["other.mocks.ts"]);
}
