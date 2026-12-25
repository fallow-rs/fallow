use super::common::create_config;

/// The unused dev dependencies of an app that imports `src/{entry}`.
fn unused_dev_dependencies(entry: &str, files: &[(&str, &str)]) -> Vec<String> {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    let write = |path: &str, contents: &str| {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("create dir");
        std::fs::write(path, contents).expect("write file");
    };
    write(
        "package.json",
        r#"{ "name": "app", "private": true, "main": "src/main.js",
            "devDependencies": { "less": "4.0.0", "stylus": "0.64.0" } }"#,
    );
    write("src/main.js", &format!("import './{entry}';\n"));
    for (path, contents) in files {
        write(path, contents);
    }

    let results = crate::run(&create_config(root.to_path_buf())).expect("analysis should succeed");

    assert!(
        results.dev_dependencies_in_production.is_empty(),
        "{entry}: the bundler loads the package at build time"
    );
    let mut unused: Vec<String> = results
        .unused_dev_dependencies
        .iter()
        .map(|finding| finding.dep.package_name.clone())
        .collect();
    unused.sort_unstable();
    unused
}

/// A bundler loads `less` and `stylus` by the extension of a stylesheet or by
/// the `lang` of a `<style>` block, so no source file imports the package.
#[test]
fn a_reachable_stylesheet_credits_its_preprocessor_package() {
    const LESS: &str = "<p>x</p>\n<style lang=\"less\">.a { .b { color: red } }</style>\n";
    for (entry, contents, expected) in [
        ("a.less", ".a {}\n", &["stylus"][..]),
        ("a.styl", ".a\n  color red\n", &["less"]),
        ("a.stylus", ".a\n  color red\n", &["less"]),
        ("a.css", ".a {}\n", &["less", "stylus"]),
        ("A.vue", LESS, &["stylus"]),
        ("A.svelte", LESS, &["stylus"]),
        ("A.astro", LESS, &["stylus"]),
        ("A.vue", "<style lang=\"stylus\">.a</style>\n", &["less"]),
        ("A.vue", "<style lang=\"styl\">.a</style>\n", &["less"]),
        ("A.vue", "<style>.a {}</style>\n", &["less", "stylus"]),
        (
            "A.vue",
            "<!-- <style lang=\"less\"></style> -->\n<p />\n",
            &["less", "stylus"],
        ),
    ] {
        let path = format!("src/{entry}");
        assert_eq!(
            unused_dev_dependencies(entry, &[(&path, contents)]),
            expected,
            "{entry}: {contents}"
        );
    }

    let stray = [
        ("src/a.css", ".a {}\n"),
        ("src/stray.less", ".a {}\n"),
        ("src/Stray.vue", LESS),
    ];
    assert_eq!(
        unused_dev_dependencies("a.css", &stray),
        ["less", "stylus"],
        "a stylesheet that nothing imports gives no credit"
    );
}
