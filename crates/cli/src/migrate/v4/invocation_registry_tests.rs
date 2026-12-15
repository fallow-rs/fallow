//! The v3 registry check of the flag table. Each branch keeps its own copy,
//! so that `invocations.rs` stays the same on main and on version 4.

use super::*;

#[test]
fn each_dead_code_flag_maps_to_the_codes_of_its_filter() {
    use crate::rule_selection::RuleCommand;
    for flag in fallow_types::issue_meta::DEAD_CODE_FILTER_FLAGS.iter() {
        let name = flag.trim_start_matches("--");
        let rule = DEAD_CODE_FLAGS
            .iter()
            .find(|rule| rule.flag == name)
            .unwrap_or_else(|| panic!("{flag} has no v4 names"));
        let mut expected: Vec<&str> = fallow_types::issue_meta::ISSUE_KIND_META
            .iter()
            .filter(|meta| meta.filter_flag == Some(*flag))
            .map(|meta| meta.code)
            .collect();
        let command = if rule.architecture {
            RuleCommand::Architecture
        } else {
            RuleCommand::DeadCode
        };
        let only = rule
            .names
            .iter()
            .map(|name| (*name).to_owned())
            .collect::<Vec<_>>();
        let filters = crate::rule_selection::rule_filters(command, Some(&only), None, &[])
            .expect(name)
            .expect(name);
        let crate::rule_selection::RuleSelection::Only(list) = filters.rule_selection else {
            panic!("{name}");
        };
        let mut kept = list.kept;
        expected.sort_unstable();
        kept.sort_unstable();
        assert_eq!(kept, expected, "{flag}");
    }
    assert_eq!(
        DEAD_CODE_FLAGS.len(),
        fallow_types::issue_meta::DEAD_CODE_FILTER_FLAGS.len()
    );
}
