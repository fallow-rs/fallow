//! The base config as evidence of the code that was in use at the base.

use fallow_config::{FallowConfig, RulesConfig, Severity, WorkspaceConfig, WorkspaceSettings};

/// Change the base config `base` so that it finds the unused code of the base
/// with the options of `head` that only decide what a report shows.
///
/// The entry points, the plugins and the other options that decide which code
/// is in use stay. A change of a report option then never makes old unused
/// code look like code that was in use. The rules for unused code all run,
/// because the head rules decide which findings the comparison needs.
pub(super) fn report_unused_code_as(base: &mut FallowConfig, head: &FallowConfig) {
    base.ignore_findings.clone_from(&head.ignore_findings);
    base.ignore_dependencies
        .clone_from(&head.ignore_dependencies);
    base.ignore_exports.clone_from(&head.ignore_exports);
    base.ignore_exports_used_in_file
        .clone_from(&head.ignore_exports_used_in_file);
    base.keep_export_tags.clone_from(&head.keep_export_tags);
    base.ignore_decorators.clone_from(&head.ignore_decorators);
    base.used_class_members.clone_from(&head.used_class_members);
    base.effect = head.effect;
    base.test_only_exports = head.test_only_exports;
    base.include_entry_exports = head.include_entry_exports;
    report_workspaces_as(&mut base.workspaces, head.workspaces.as_ref());
    base.rules.clone_from(&head.rules);
    base.overrides.clear();
    report_unused_code(&mut base.rules);
}

fn report_workspaces_as(base: &mut Option<WorkspaceConfig>, head: Option<&WorkspaceConfig>) {
    if let Some(base) = base {
        for settings in base.settings.values_mut() {
            *settings = WorkspaceSettings {
                ignore_plugin_entries: std::mem::take(&mut settings.ignore_plugin_entries),
                ..WorkspaceSettings::default()
            };
        }
    }
    let Some(head) = head.filter(|head| !head.settings.is_empty()) else {
        return;
    };
    let base = base.get_or_insert_with(|| WorkspaceConfig {
        patterns: Vec::new(),
        changed_since: std::collections::BTreeMap::default(),
        settings: std::collections::BTreeMap::default(),
        unknown_keys: std::collections::BTreeMap::default(),
    });
    for (workspace, head) in &head.settings {
        let settings = base.settings.entry(workspace.clone()).or_default();
        settings
            .ignore_dependencies
            .clone_from(&head.ignore_dependencies);
        settings.include_entry_exports = head.include_entry_exports;
    }
}

const fn report_unused_code(rules: &mut RulesConfig) {
    rules.unused_files = Severity::Warn;
    rules.unused_exports = Severity::Warn;
    rules.unused_types = Severity::Warn;
    rules.unused_enum_members = Severity::Warn;
    rules.unused_namespace_members = Severity::Warn;
    rules.unused_store_members = Severity::Warn;
    rules.unused_class_members = Severity::Warn;
    rules.unused_protected_class_members = Severity::Warn;
    rules.unused_dependencies = Severity::Warn;
    rules.unused_dev_dependencies = Severity::Warn;
    rules.unused_optional_dependencies = Severity::Warn;
    rules.unused_package_imports = Severity::Warn;
    rules.stale_suppressions = Severity::Warn;
    rules.test_only_files = Severity::Warn;
    rules.test_only_exports = Severity::Warn;
    rules.test_only_dependencies = Severity::Warn;
    rules.type_only_dependencies = Severity::Warn;
}
