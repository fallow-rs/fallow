use crate::common::{create_config, fixture_path};

/// `toString` is an `Object.prototype` runtime protocol member that string
/// coercion, logging, and formatting invoke implicitly. Every class `toString`
/// member is credited as used, while genuine dead members on those classes keep
/// reporting.
#[test]
fn class_to_string_is_runtime_protocol() {
    let root = fixture_path("issue-1638-tostring-coercion");
    let config = create_config(root);
    let results = fallow_core::analyze(&config).expect("analysis should succeed");

    let unused_members: Vec<String> = results
        .unused_class_members
        .iter()
        .map(|m| format!("{}.{}", m.member.parent_name, m.member.member_name))
        .collect();

    assert!(
        !unused_members.contains(&"Money.toString".to_string()),
        "template-literal-coerced `Money.toString` must be credited: {unused_members:?}"
    );
    assert!(
        !unused_members.contains(&"Label.toString".to_string()),
        "`String(...)`-coerced `Label.toString` must be credited: {unused_members:?}"
    );
    assert!(
        !unused_members.contains(&"Tag.toString".to_string()),
        "string-concat-coerced `Tag.toString` must be credited: {unused_members:?}"
    );
    assert!(
        !unused_members.contains(&"NotCoerced.toString".to_string()),
        "`toString` is a universal runtime protocol method and must be credited: \
         {unused_members:?}"
    );

    // Non-vacuous controls: genuine dead members on the credited classes must
    // still report.
    assert!(
        unused_members.contains(&"Money.deadMoney".to_string()),
        "a genuinely-unused member on a coerced class must still report: {unused_members:?}"
    );
    assert!(
        unused_members.contains(&"Label.deadLabel".to_string()),
        "a genuinely-unused member on a coerced class must still report: {unused_members:?}"
    );
    assert!(
        unused_members.contains(&"Tag.deadTag".to_string()),
        "a genuinely-unused member on a coerced class must still report: {unused_members:?}"
    );
}
