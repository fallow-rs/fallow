use std::path::Path;

use super::common::create_config;

/// The unresolved imports and the unused stylesheets of an application that
/// imports `src/{entry}`.
fn findings(
    vite: &str,
    config: &str,
    entry: &str,
    files: &[(&str, &str)],
) -> (Vec<String>, Vec<String>) {
    let project = tempfile::tempdir().expect("project");
    let root = project.path();
    let write = |path: &str, contents: &str| {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("directory");
        std::fs::write(path, contents).expect("file");
    };
    write(
        "package.json",
        &format!(
            r#"{{"name":"app","private":true,"devDependencies":{{"vite":"{vite}","sass":"1","less":"4","kit":"1"}}}}"#
        ),
    );
    write("vite.config.js", config);
    write("src/main.js", &format!("import './{entry}';\n"));
    for (path, contents) in files {
        write(path, contents);
    }
    let results = crate::run(&create_config(root.to_path_buf())).expect("analysis");
    let mut unresolved: Vec<_> = results
        .unresolved_imports
        .iter()
        .map(|issue| issue.import.specifier.clone())
        .collect();
    unresolved.sort_unstable();
    let mut unused: Vec<_> = results
        .unused_files
        .iter()
        .filter_map(|issue| issue.file.path.strip_prefix(root).ok())
        .map(|path: &Path| path.to_string_lossy().replace('\\', "/"))
        .collect();
    unused.sort_unstable();
    (unresolved, unused)
}

fn preprocessor(options: &str) -> String {
    format!("export default {{ css: {{ preprocessorOptions: {{ {options} }} }} }};\n")
}

/// Vite 7 and later have only the modern Sass API, which reads `loadPaths`. Vite 5
/// uses the legacy API by default, which reads `includePaths`. Vite 6 can use both.
/// An entry of the other Sass syntax can load the file, so both blocks apply.
#[test]
fn a_sass_import_reads_the_load_path_option_of_the_vite_version() {
    let theme = ("shared/_theme.scss", "$a: 1;\n");
    for (vite, options, is_resolved) in [
        ("8.0.0", r#"scss: { loadPaths: ["shared"] }"#, true),
        (
            "8.0.0",
            r#"scss: { loadPaths: [path.resolve(__dirname, "shared")] }"#,
            true,
        ),
        ("8.0.0", r#"scss: { includePaths: ["shared"] }"#, false),
        ("8.0.0", r#"sass: { loadPaths: ["shared"] }"#, true),
        ("6.0.0", r#"scss: { includePaths: ["shared"] }"#, false),
        (
            "6.0.0",
            r#"scss: { api: "legacy", includePaths: ["shared"] }"#,
            true,
        ),
        ("5.0.0", r#"scss: { loadPaths: ["shared"] }"#, false),
        ("5.0.0", r#"scss: { includePaths: ["shared"] }"#, true),
        (
            "5.4.0",
            r#"scss: { api: "modern", loadPaths: ["shared"] }"#,
            true,
        ),
        ("latest", r#"scss: { includePaths: ["shared"] }"#, true),
        ("8.0.0", r#"less: { paths: ["shared"] }"#, false),
    ] {
        let files = [("src/a.scss", "@use \"theme\";\n"), theme];
        let (unresolved, unused) = findings(vite, &preprocessor(options), "a.scss", &files);
        if is_resolved {
            assert!(
                unresolved.is_empty() && unused.is_empty(),
                "{vite} {options}: {unresolved:?} {unused:?}"
            );
        } else {
            assert_eq!(unresolved, ["./theme"], "{vite} {options}");
            assert_eq!(unused, ["shared/_theme.scss"], "{vite} {options}");
        }
    }
}

/// A load path goes after the file next to the stylesheet and after a package.
#[test]
fn a_load_path_goes_after_the_other_lookups() {
    let config = preprocessor(r#"scss: { loadPaths: ["shared", "node_modules/kit/styles"] }"#);
    let files = [
        (
            "src/a.scss",
            "@use \"near\";\n@use \"grid\";\n@use \"../sub/up\";\n@use \"tokens\";\n@use \"missing\";\n",
        ),
        ("src/_near.scss", "\n"),
        ("shared/_near.scss", "\n"),
        ("shared/grid/_index.scss", "\n"),
        ("sub/_up.scss", "\n"),
        ("node_modules/kit/package.json", r#"{"name":"kit"}"#),
        ("node_modules/kit/styles/_tokens.scss", "\n"),
    ];
    let (unresolved, unused) = findings("8.0.0", &config, "a.scss", &files);
    assert_eq!(unresolved, ["./missing"]);
    assert_eq!(unused, ["shared/_near.scss"]);
}

/// Less reads the working directory after `paths`, also without an option.
#[test]
fn a_less_import_reads_its_paths_and_the_working_directory() {
    let files = [
        (
            "src/a.less",
            "@import \"theme\";\n@import \"styles/base\";\n@import \"missing\";\n",
        ),
        ("shared/theme.less", "\n"),
        ("styles/base.less", "\n"),
    ];
    let with_paths = preprocessor(r#"less: { paths: ["shared"] }"#);
    let (unresolved, unused) = findings("8.0.0", &with_paths, "a.less", &files);
    assert_eq!(unresolved, ["./missing"]);
    assert!(unused.is_empty(), "{unused:?}");

    let (unresolved, unused) = findings("8.0.0", "export default {};\n", "a.less", &files);
    assert_eq!(unresolved, ["./missing", "./theme"]);
    assert_eq!(unused, ["shared/theme.less"]);
}

/// When Fallow cannot read the load paths, a bare name uses each stylesheet whose
/// path ends with it. The match covers full path segments.
#[test]
fn an_unknown_load_path_gives_no_finding_for_a_bare_name() {
    let files = [
        (
            "src/a.scss",
            "@use \"theme\";\n@use \"ui/grid\";\n@use \"elsewhere\";\n@use \"../gone\";\n",
        ),
        ("one/_theme.scss", "\n"),
        ("two/theme.scss", "\n"),
        ("two/my-theme.scss", "\n"),
        ("lib/ui/grid/_index.scss", "\n"),
        ("lib/gui/grid.scss", "\n"),
    ];
    for options in [
        "scss: { loadPaths: findPaths() }",
        "scss: { loadPaths: [\"none\", ...findPaths()] }",
        "scss: { ...shared }",
        "scss: { importers: [importer] }",
        "scss: { loadPaths: list } } } };\nconst list = [];\nfunction add() { list.push(dir); }\nexport const other = { a: { b: {",
        "scss: { loadPaths: [\"../outside\"] }",
    ] {
        let (unresolved, unused) = findings("8.0.0", &preprocessor(options), "a.scss", &files);
        assert_eq!(unresolved, ["../gone"], "{options}");
        assert_eq!(
            unused,
            ["lib/gui/grid.scss", "two/my-theme.scss"],
            "{options}"
        );
    }
}

/// The file that `additionalData` loads through a load path is in use.
#[test]
fn additional_data_reads_the_load_paths() {
    let config =
        preprocessor(r#"scss: { loadPaths: ["shared"], additionalData: `@use "theme";` }"#);
    let files = [
        ("src/a.scss", "a { color: red }\n"),
        ("shared/_theme.scss", "\n"),
        ("shared/_other.scss", "\n"),
    ];
    let (_, unused) = findings("8.0.0", &config, "a.scss", &files);
    assert_eq!(unused, ["shared/_other.scss"]);
}

#[test]
fn a_config_function_with_two_results_can_have_unknown_load_paths() {
    let config = r#"export default ({ command }) => {
  if (command === "build") return { css: { preprocessorOptions: { scss: { loadPaths: ["shared"] } } } };
  return {};
};
"#;
    let files = [
        ("src/a.scss", "@use \"theme\";\n"),
        ("shared/_theme.scss", "\n"),
    ];
    let (unresolved, unused) = findings("8.0.0", config, "a.scss", &files);
    assert!(
        unresolved.is_empty() && unused.is_empty(),
        "{unresolved:?} {unused:?}"
    );
}

/// The order of the directories can depend on a condition.
#[test]
fn each_file_with_the_name_in_a_load_path_is_in_use() {
    let config = preprocessor(r#"scss: { loadPaths: isProd ? ["one"] : ["two"] }"#);
    let files = [
        ("src/a.scss", "@use \"theme\";\n"),
        ("one/_theme.scss", "\n"),
        ("two/_theme.scss", "\n"),
    ];
    let (unresolved, unused) = findings("8.0.0", &config, "a.scss", &files);
    assert!(
        unresolved.is_empty() && unused.is_empty(),
        "{unresolved:?} {unused:?}"
    );
}

#[test]
fn an_empty_importer_list_keeps_the_finding() {
    let config = preprocessor("scss: { importers: [] }");
    let files = [("src/a.scss", "@use \"missing\";\n")];
    let (unresolved, _) = findings("8.0.0", &config, "a.scss", &files);
    assert_eq!(unresolved, ["./missing"]);
}

/// The legacy Sass API of Vite 5 reads the working directory without an option.
#[test]
fn the_legacy_sass_api_reads_the_working_directory() {
    let files = [
        ("src/a.scss", "@use \"styles/theme\";\n"),
        ("styles/_theme.scss", "\n"),
    ];
    let config = "export default {};\n";
    let (unresolved, _) = findings("5.0.0", config, "a.scss", &files);
    assert!(unresolved.is_empty(), "{unresolved:?}");
    let (unresolved, _) = findings("8.0.0", config, "a.scss", &files);
    assert_eq!(unresolved, ["./styles/theme"]);
}

/// Less adds only `.less` to a name in a load path.
#[test]
fn a_less_load_path_does_not_give_a_css_file() {
    let config = preprocessor(r#"less: { paths: ["one", "two"] }"#);
    let files = [
        ("src/a.less", "@import \"theme\";\n"),
        ("one/theme.css", "\n"),
        ("two/theme.less", "\n"),
    ];
    let (unresolved, unused) = findings("8.0.0", &config, "a.less", &files);
    assert!(unresolved.is_empty(), "{unresolved:?}");
    assert_eq!(unused, ["one/theme.css"]);
}

/// An installed package goes before a load path, also in `additionalData`.
#[test]
fn additional_data_reads_a_package_before_the_load_paths() {
    let config = preprocessor(r#"scss: { loadPaths: ["shared"], additionalData: `@use "kit";` }"#);
    let files = [
        ("src/a.scss", "a { color: red }\n"),
        ("shared/_kit.scss", "\n"),
        ("node_modules/kit/package.json", r#"{"name":"kit"}"#),
        ("node_modules/kit/_index.scss", "\n"),
    ];
    let (_, unused) = findings("8.0.0", &config, "a.scss", &files);
    assert_eq!(unused, ["shared/_kit.scss"]);
}
