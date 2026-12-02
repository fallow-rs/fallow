use crate::common::{create_config, fixture_path};

/// A class with a named export and a default export is one class. A member
/// use through either name credits the member, and each unused member is
/// reported once, under the named export. See issue #5618.
#[test]
fn class_with_named_and_default_export_is_one_class() {
    let root = fixture_path("class-member-default-alias");
    let results = fallow_core::analyze(&create_config(root)).expect("analysis should succeed");

    let unused_members: Vec<String> = results
        .unused_class_members
        .iter()
        .map(|m| format!("{}.{}", m.member.parent_name, m.member.member_name))
        .collect();

    assert_eq!(unused_members, ["Widget.unused"]);
}

/// When a consumer imports only one name of a class, the report uses that
/// name, and each unused member is still reported once. See issue #5618.
#[test]
fn class_used_through_one_alias_keeps_its_findings() {
    let root = fixture_path("class-member-default-only-alias");
    let results = fallow_core::analyze(&create_config(root)).expect("analysis should succeed");

    let mut unused_members: Vec<String> = results
        .unused_class_members
        .iter()
        .map(|m| format!("{}.{}", m.member.parent_name, m.member.member_name))
        .collect();
    unused_members.sort();

    assert_eq!(unused_members, ["Tool.idle", "default.unused"]);
}
