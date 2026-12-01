use crate::common::{create_config, fixture_path};

/// `new pages.Page(pages.label()).go()` in a Playwright test reads the
/// `label` member of the `pages` fixture in the arguments of the `new`
/// expression. The receiver `pages.Page` of `go` must not hide that read.
#[test]
fn fixture_read_in_new_receiver_arguments_is_credited() {
    let root = fixture_path("playwright-fixture-new-receiver-arguments");
    let results = fallow_core::analyze(&create_config(root)).expect("analysis should succeed");

    let unused: Vec<String> = results
        .unused_class_members
        .iter()
        .map(|m| format!("{}.{}", m.member.parent_name, m.member.member_name))
        .collect();

    assert_eq!(unused, ["Pages.idle"]);
}
