//! Issue #6547: a `declare module '<package name>'` block in a module file
//! augments declarations that a workspace package exports. The augmentation
//! is a use of each interface and namespace member that it merges into, also
//! when the package entry exports it and `includeEntryExports` is on. A value
//! export of the same name does not merge with an interface, so it keeps its
//! `unused-export` finding. An export that no file uses or augments keeps its
//! finding.

use super::common::{create_config, fixture_path};

#[test]
fn package_augmentation_credits_the_augmented_interface() {
    let root = fixture_path("issue-6547-package-augmentation");
    let mut config = create_config(root);
    config.force_include_entry_exports();
    let results = crate::run(&config).expect("analysis should succeed");

    let lib_names = |findings: Vec<(String, String)>| -> Vec<String> {
        let mut names: Vec<String> = findings
            .into_iter()
            .filter(|(path, _)| path.ends_with("packages/lib/src/index.ts"))
            .map(|(_, name)| name)
            .collect();
        names.sort();
        names
    };
    let unused_types = lib_names(
        results
            .unused_types
            .iter()
            .map(|t| {
                (
                    t.export.path.to_string_lossy().replace('\\', "/"),
                    t.export.export_name.clone(),
                )
            })
            .collect(),
    );
    let unused_exports = lib_names(
        results
            .unused_exports
            .iter()
            .map(|e| {
                (
                    e.export.path.to_string_lossy().replace('\\', "/"),
                    e.export.export_name.clone(),
                )
            })
            .collect(),
    );
    let unused_members = lib_names(
        results
            .unused_namespace_members
            .iter()
            .map(|finding| {
                let member = &finding.member;
                (
                    member.path.to_string_lossy().replace('\\', "/"),
                    format!("{}.{}", member.parent_name, member.member_name),
                )
            })
            .collect(),
    );

    assert_eq!(
        unused_types,
        ["UnusedOptions"],
        "the augmentation credits `Register` and `Plugins`; only the type that \
         no file uses or augments is reported"
    );
    assert_eq!(
        unused_exports,
        ["Store"],
        "an interface in the augmentation does not merge with the value `Store`"
    );
    assert_eq!(
        unused_members,
        ["Plugins.Unused"],
        "the augmentation credits the namespace member `Plugins.Options`"
    );
}
