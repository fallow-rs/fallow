//! The base config as evidence of the code that was in use at the base.

use fallow_config::{
    ExternalPluginDef, FallowConfig, IgnoreExportsUsedInFileConfig, KeepExportTags, Severity,
    WorkspaceConfig,
};

/// Change the base config `base` into the config `head`, with only the options
/// of `base` that decide which code is in use.
///
/// The run of this config then has the same checks and the same report
/// options as the head run. Thus a finding that only one of the two runs
/// reports comes from the entry points, the plugins or another option about
/// use, not from a rule that the change turned on.
pub(super) fn keep_usage_of(base: &mut FallowConfig, head: &FallowConfig) {
    let usage = std::mem::replace(base, head.clone());
    base.entry = usage.entry;
    base.support_entry = usage.support_entry;
    base.dynamically_loaded = usage.dynamically_loaded;
    base.ignore_patterns = usage.ignore_patterns;
    base.ignore_workspaces = usage.ignore_workspaces;
    base.ignore_command_entries = usage.ignore_command_entries;
    base.framework = plugins(usage.framework, &head.framework);
    base.plugins = usage.plugins;
    base.auto_imports = usage.auto_imports;
    base.contract_consumers = usage.contract_consumers;
    base.public_packages = usage.public_packages;
    base.resolve = usage.resolve;
    // The run keeps the production modes of the head, so this gives only
    // `production.ignore`.
    base.production = usage.production;
    base.production_sources = usage.production_sources;
    base.paths = usage.paths;
    base.code = usage.code;
    base.workspaces = workspaces(usage.workspaces, head.workspaces.as_ref());
    // The policy comes from files of the head, and the audit compares it in a
    // pass of its own.
    base.rule_packs.clear();
    base.banned_dependencies = fallow_config::BannedDependenciesConfig::default();
}

/// Report each unused file and each unused export, also the ones that an
/// option of `config` hides.
///
/// The analysis skips the declarations in an unused file and the members of an
/// unused export, so these findings show that such a declaration is old.
pub(super) fn report_all_unused_code(config: &mut FallowConfig) {
    config.rules.unused_files = Severity::Warn;
    config.rules.unused_exports = Severity::Warn;
    for group in &mut config.overrides {
        group.rules.unused_files = None;
        group.rules.unused_exports = None;
    }
    config.ignore_exports.clear();
    config.ignore_exports_used_in_file = IgnoreExportsUsedInFileConfig::Bool(false);
    config.keep_export_tags = KeepExportTags::from(Vec::new());
}

/// The inline plugins of `usage`, with the `usedClassMembers` rules of the
/// plugins of `head` with the same names. Such a rule only hides a finding, as
/// the `usedClassMembers` option of the config does.
fn plugins(
    mut usage: Vec<ExternalPluginDef>,
    head: &[ExternalPluginDef],
) -> Vec<ExternalPluginDef> {
    for plugin in &mut usage {
        plugin.used_class_members = head
            .iter()
            .find(|other| other.name == plugin.name)
            .map_or_default(|other| other.used_class_members.clone());
    }
    usage
}

/// The workspaces of `usage` with the report settings of `head`.
fn workspaces(
    usage: Option<WorkspaceConfig>,
    head: Option<&WorkspaceConfig>,
) -> Option<WorkspaceConfig> {
    let Some(usage) = usage else {
        let mut head = head?.clone();
        head.patterns.clear();
        for settings in head.settings.values_mut() {
            settings.ignore_plugin_entries.clear();
        }
        return Some(head);
    };
    let mut merged = WorkspaceConfig {
        settings: head.map_or_default(|head| head.settings.clone()),
        ..usage.clone()
    };
    for settings in merged.settings.values_mut() {
        settings.ignore_plugin_entries.clear();
    }
    for (workspace, settings) in usage.settings {
        merged
            .settings
            .entry(workspace)
            .or_default()
            .ignore_plugin_entries = settings.ignore_plugin_entries;
    }
    Some(merged)
}
