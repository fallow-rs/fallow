//! `import(new URL("./x.js", import.meta.url))` loads the same module as
//! `import("./x.js")`, so the names that the result reads stay used. Each
//! other use of the URL credits `default` only.

use super::common::{create_config, fixture_path};

fn file_name(path: &std::path::Path) -> String {
    let path = path.to_string_lossy().replace('\\', "/");
    path.rsplit('/').next().unwrap_or_default().to_string()
}

#[cfg_attr(miri, ignore)]
#[test]
fn import_of_a_module_url_credits_the_names_that_the_result_reads() {
    let root = fixture_path("import-new-url");
    let config = create_config(root);
    let results = crate::run(&config).expect("analysis should succeed");

    let mut unused: Vec<String> = results
        .unused_exports
        .iter()
        .map(|finding| {
            format!(
                "{}:{}",
                file_name(&finding.export.path),
                finding.export.export_name
            )
        })
        .collect();
    unused.sort();
    assert_eq!(
        unused,
        [
            "alias.js:unusedAlias",
            "cli.js:default",
            "cli.js:unusedCli",
            "held.js:unusedHeld",
        ]
    );

    let mut unresolved: Vec<String> = results
        .unresolved_imports
        .iter()
        .map(|finding| format!("{}:{}", finding.import.line, finding.import.specifier))
        .collect();
    unresolved.sort();
    assert_eq!(unresolved, ["11:../src/missing.js", "13:../src/gone.js"]);
}
