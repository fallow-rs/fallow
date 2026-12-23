//! `unused-component-prop` for a React prop that the props type declares and
//! the component never destructures or reads (issue #7194).

use super::common::{create_config, fixture_path};

fn findings(config: &fallow_config::ResolvedConfig) -> Vec<(String, u32, String, String)> {
    crate::run(config)
        .expect("analysis should succeed")
        .unused_component_props
        .iter()
        .map(|finding| {
            let prop = &finding.prop;
            let file = prop.path.file_name().expect("file name");
            (
                file.to_string_lossy().into_owned(),
                prop.line,
                prop.component_name.clone(),
                prop.prop_name.clone(),
            )
        })
        .collect()
}

/// `Quiet.tsx` holds the shapes that must stay quiet. The exported component
/// in `Exported.tsx` keeps its public contract. So does the exported component
/// that shares its props type with a local component, in both source orders
/// (`LocalFirst.tsx` and `ExportedFirst.tsx`).
///
/// `TabList.tsx` reads `value` of the `Tab` element, so only `unread` has no
/// reader. `SpreadList.tsx` can read any prop of the elements in
/// `SpreadItems.tsx`, but it does not get the elements of the other files. Its
/// import of `main.tsx` makes a cycle, which must not silence `Local.tsx`.
/// `ItemReader.tsx` spreads the props of an element that it imports, and
/// `Comparator.tsx` compares the props of a component that it imports.
/// `Picture.tsx` has a sibling for another platform.
#[test]
fn reports_each_declared_prop_without_a_read() {
    let config = create_config(fixture_path("unused-react-prop-declared"));
    let expected = [
        (2, "Taken"),
        (4, "NeverRead"),
        (7, "NeverTaken"),
        (10, "Inline"),
    ]
    .map(|(line, component)| ("Local.tsx", line, component, "isLast"))
    .into_iter()
    .chain([("Tabs.tsx", 4, "Tab", "unread")])
    .map(|(file, line, component, prop)| {
        (
            file.to_string(),
            line,
            component.to_string(),
            prop.to_string(),
        )
    })
    .collect::<Vec<_>>();
    assert_eq!(findings(&config), expected);
}

/// The pattern matches the props parameter of `NeverRead` and `Inline`, and the
/// prop name of the components that destructure.
#[test]
fn ignore_pattern_matches_the_local_name() {
    let mut config = create_config(fixture_path("unused-react-prop-declared"));
    config.unused_component_props_ignore = Some(regex::Regex::new("^(_|props$)").expect("regex"));
    let components: Vec<String> = findings(&config)
        .into_iter()
        .map(|(_, _, component, _)| component)
        .collect();
    assert_eq!(components, ["Taken", "NeverTaken", "Tab"]);
}
