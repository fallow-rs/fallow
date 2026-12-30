use crate::common::{create_config, fixture_path};

#[test]
fn one_local_name_keeps_the_class_of_each_scope() {
    let config = create_config(fixture_path("one-local-name-two-classes"));
    let results = crate::run(&config).expect("analysis should succeed");
    let mut classes: Vec<_> = results
        .unused_class_members
        .iter()
        .map(|m| format!("{}.{}", m.member.parent_name, m.member.member_name))
        .collect();
    let mut stores: Vec<_> = results
        .unused_store_members
        .iter()
        .map(|m| m.member.member_name.as_str())
        .collect();
    classes.sort();
    stores.sort_unstable();
    assert_eq!(
        classes,
        ["MemoB.dead", "ParamB.dead", "UntypedB.dead"],
        "stores: {stores:?}"
    );
    assert_eq!(stores, ["deadA", "deadB"]);
}
