//! Issue #6547: a `declare module '<package name>'` block in a module file
//! augments an interface that a workspace package exports. The augmentation
//! is a use of that interface, also when the package entry exports it and
//! `includeEntryExports` is on. An export that no file uses or augments keeps
//! its `unused-type` finding.

use super::common::{create_config, fixture_path};

#[test]
fn package_augmentation_credits_the_augmented_interface() {
    let root = fixture_path("issue-6547-package-augmentation");
    let mut config = create_config(root);
    config.include_entry_exports = true;
    let results = crate::run(&config).expect("analysis should succeed");

    let unused_types: Vec<(String, &str)> = results
        .unused_types
        .iter()
        .map(|t| {
            (
                t.export.path.to_string_lossy().replace('\\', "/"),
                t.export.export_name.as_str(),
            )
        })
        .collect();

    assert!(
        !unused_types
            .iter()
            .any(|(path, name)| path.ends_with("packages/lib/src/index.ts") && *name == "Register"),
        "the augmentation in apps/web credits `Register`: {unused_types:?}"
    );
    assert!(
        unused_types
            .iter()
            .any(|(path, name)| path.ends_with("packages/lib/src/index.ts")
                && *name == "UnusedOptions"),
        "an interface that no file uses or augments keeps its finding: {unused_types:?}"
    );
}
