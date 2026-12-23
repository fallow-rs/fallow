use super::common::{create_config, fixture_path};

fn relative(root: &std::path::Path, path: &std::path::Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

#[test]
fn astro_integration_entrypoints_credit_only_the_exports_that_astro_reads() {
    // The integrations of the fixture register each file below `src` except
    // `dead.astro`. Each registered file also has an export `extra` that Astro
    // does not read. The adapter is the exception: it names its own exports.
    let root = fixture_path("astro-integration-entrypoints");
    let config = create_config(root.clone());
    let results = crate::run(&config).expect("analysis should succeed");

    let unused_files: Vec<String> = results
        .unused_files
        .iter()
        .map(|finding| relative(&root, &finding.file.path))
        .collect();
    assert_eq!(unused_files, ["src/routes/dead.astro"]);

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
            "src/integrations/pages/d.astro:extra",
            "src/integrations/pages/e.astro:extra",
            "src/integrations/pages/f.astro:extra",
            "src/integrations/pages/g.astro:extra",
            "src/integrations/pages/h.astro:extra",
            "src/lib/client.ts:extra",
            "src/lib/directive.ts:extra",
            "src/lib/preview.ts:extra",
            "src/lib/server.ts:extra",
            "src/routes/a.astro:extra",
            "src/routes/b.ts:extra",
            "src/routes/c.tsx:extra",
            "src/routes/mw.ts:extra",
        ]
    );

    // An integration that registers two pages imports no name from them.
    assert!(results.duplicate_exports.is_empty());
    // The pages import a constant of the integration that registers them. A
    // `new URL(...)` is a lazy edge, but a path that Astro loads closes no cycle.
    for page in ["d.astro", "g.astro"] {
        assert!(
            results
                .circular_dependencies
                .iter()
                .all(|finding| { finding.cycle.files.iter().all(|file| !file.ends_with(page)) }),
            "{page} must be in no cycle"
        );
    }
    // `astro.config.mjs` registers `gone.astro`, which does not exist.
    assert!(results.unresolved_imports.is_empty());
}
