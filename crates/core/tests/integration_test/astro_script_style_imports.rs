use super::common::{create_config, fixture_path};

fn relative(root: &std::path::Path, path: &std::path::Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

#[test]
fn astro_client_scripts_and_styles_import_like_a_module_and_a_stylesheet() {
    let root = fixture_path("astro-script-style-imports");
    let config = create_config(root.clone());
    let results = crate::run(&config).expect("analysis should succeed");

    // Astro does not bundle a block in a comment, in a `<template>` or in an
    // `<svg>`, an `is:inline` block, a style in an expression or a style whose
    // body a directive replaces, so their targets stay unused. Markup in a
    // script string is text. A Sass partial never resolves to a script.
    let mut unused_files: Vec<String> = results
        .unused_files
        .iter()
        .map(|finding| relative(&root, &finding.file.path))
        .collect();
    unused_files.sort();
    assert_eq!(
        unused_files,
        [
            "src/lib/commented.ts",
            "src/lib/in-template.ts",
            "src/lib/inline.ts",
            "src/styles/_theme.ts",
            "src/styles/commented.css",
            "src/styles/dead.css",
            "src/styles/in-expression.css",
            "src/styles/in-string.css",
            "src/styles/in-svg.css",
            "src/styles/inline.css",
            "src/styles/replaced.css",
        ]
    );

    // A dynamic import of a script credits only the members that this script
    // reads. The frontmatter has another binding with the same name, and that
    // one credits only the members that the frontmatter reads.
    let mut unused_exports: Vec<String> = results
        .unused_exports
        .iter()
        .map(|finding| {
            format!(
                "{}:{}",
                relative(&root, &finding.export.path),
                finding.export.export_name
            )
        })
        .collect();
    unused_exports.sort();
    assert_eq!(
        unused_exports,
        [
            "src/lib/destr.ts:dead",
            "src/lib/dyn.ts:dead",
            "src/lib/named.ts:dead",
            "src/lib/page.ts:dead",
            "src/lib/then.ts:dead",
        ]
    );

    let unused_dependencies: Vec<&str> = results
        .unused_dependencies
        .iter()
        .map(|dep| dep.dep.package_name.as_str())
        .collect();
    assert_eq!(unused_dependencies, ["unused-control"]);

    assert!(results.unused_class_members.is_empty());

    // Astro before 7 ships `<script type="module">` unchanged, so a path from
    // the site root in it is not unresolved. The line shows that the spans of both block kinds map to the host file.
    let mut unresolved: Vec<(&str, u32)> = results
        .unresolved_imports
        .iter()
        .map(|finding| (finding.import.specifier.as_str(), finding.import.line))
        .collect();
    unresolved.sort_unstable();
    assert_eq!(
        unresolved,
        [("../lib/missing", 20), ("../styles/missing.css", 59)]
    );
}
