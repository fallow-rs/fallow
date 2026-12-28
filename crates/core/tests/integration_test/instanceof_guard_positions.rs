use crate::common::{create_config, fixture_path};

#[test]
fn a_guard_gives_its_class_at_each_position() {
    let config = create_config(fixture_path("instanceof-guard-positions"));
    let results = crate::run(&config).expect("analysis should succeed");
    let mut unused: Vec<_> = results
        .unused_class_members
        .iter()
        .map(|m| format!("{}.{}", m.member.parent_name, m.member.member_name))
        .collect();
    unused.sort();
    assert_eq!(unused, ["Outside.m", "Second.dead"]);
}
