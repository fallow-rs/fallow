//! The script stage can run on an empty plugin result beside plugin detection
//! (issue #5701). Adding its result must give the same plugin result as the
//! script stage that runs on the result of plugin detection.

use std::path::PathBuf;

use rustc_hash::{FxHashMap, FxHashSet};

use super::AggregatedPluginResult;
use crate::plugins::PathRule;
use crate::scripts::DependencyBinaries;
use fallow_config::EntryPointRole;

fn plugin_detection_result() -> AggregatedPluginResult {
    let mut result = AggregatedPluginResult {
        active_plugins: vec!["vite".to_owned(), "vitest".to_owned()],
        entry_patterns: vec![(PathRule::new("src/main.ts"), "vite".to_owned())],
        path_aliases: vec![("@app".to_owned(), "src/app".to_owned())],
        ..AggregatedPluginResult::default()
    };
    result
        .entry_point_roles
        .insert("vitest".to_owned(), EntryPointRole::Test);
    result
}

/// The writes of the script stage, in the order in which it makes them.
fn run_script_stage(result: &mut AggregatedPluginResult) {
    result.script_used_packages = ["vitest", "tsx", "eslint"]
        .into_iter()
        .map(str::to_owned)
        .collect();
    let mut config_result = AggregatedPluginResult {
        active_plugins: vec!["vitest".to_owned(), "playwright".to_owned()],
        path_aliases: vec![("@lib".to_owned(), "src/lib".to_owned())],
        ..AggregatedPluginResult::default()
    };
    config_result
        .entry_point_roles
        .insert("vitest".to_owned(), EntryPointRole::Support);
    result.merge_into(config_result);
    result
        .entry_patterns
        .push((PathRule::new("scripts/seed.ts"), "scripts".to_owned()));
    result.script_used_packages.insert("prettier".to_owned());
    result.dependency_binaries = DependencyBinaries::new(
        PathBuf::from("/project"),
        FxHashMap::from_iter([("tsx".to_owned(), "tsx".to_owned())]),
        FxHashSet::from_iter(["tsx".to_owned()]),
    );
    result.dev_dependency_names = FxHashSet::from_iter(["vitest".to_owned(), "tsx".to_owned()]);
    result
        .entry_point_roles
        .entry("scripts".to_owned())
        .or_insert(EntryPointRole::Support);
}

#[test]
fn an_absorbed_script_stage_equals_the_script_stage_after_plugin_detection() {
    let mut sequential = plugin_detection_result();
    run_script_stage(&mut sequential);

    let mut scripts = AggregatedPluginResult::default();
    run_script_stage(&mut scripts);
    let mut absorbed = plugin_detection_result();
    absorbed.absorb_script_stage(scripts);

    // A hash map has no order that an output reads, so compare its entries.
    let roles = |result: &mut AggregatedPluginResult| {
        let mut roles: Vec<_> = std::mem::take(&mut result.entry_point_roles)
            .into_iter()
            .collect();
        roles.sort_by(|a, b| a.0.cmp(&b.0));
        roles
    };
    assert_eq!(roles(&mut absorbed), roles(&mut sequential));
    // The debug form holds every other field, and the hash sets in their
    // iteration order.
    assert_eq!(format!("{absorbed:?}"), format!("{sequential:?}"));
}
