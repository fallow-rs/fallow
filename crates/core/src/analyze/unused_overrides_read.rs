//! The read of the override sources and the lockfiles. The read records no
//! diagnostic, so the analysis can run it on another thread beside the
//! detectors.

use std::path::PathBuf;

use super::*;

/// Whether a dependency override rule is on, so the analysis needs the
/// override state.
fn needs_override_state(config: &ResolvedConfig) -> bool {
    config.rules.unused_dependency_overrides != Severity::Off
        || config.rules.misconfigured_dependency_overrides != Severity::Off
}

/// Read the override state when a dependency override rule is on. The read
/// records no diagnostic, so it can run on another thread beside the
/// detectors. [`super::populate_pnpm_override_findings`] records the diagnostics
/// later, in the same order as a direct read.
pub(in crate::analyze) fn read_override_state_if_needed(
    config: &ResolvedConfig,
    workspaces: &[WorkspaceInfo],
) -> Option<OverrideStateRead> {
    needs_override_state(config).then(|| read_pnpm_override_state(config, workspaces))
}

/// The override state of one read, and the diagnostics that the read found.
/// [`Self::record`] records the diagnostics in the order of the read.
pub(in crate::analyze) struct OverrideStateRead {
    state: Option<PnpmOverrideState>,
    diagnostics: Vec<OverrideReadDiagnostic>,
}

/// A diagnostic that the override read found and did not record yet.
enum OverrideReadDiagnostic {
    /// `pnpm-workspace.yaml` does not parse.
    MalformedWorkspaceYaml { yaml_path: PathBuf, error: String },
    /// A diagnostic that follows the override warning policy of
    /// [`record_override_diagnostics`].
    Override(WorkspaceDiagnostic),
}

impl OverrideStateRead {
    /// Record the diagnostics of the read and return the override state.
    pub(super) fn record(self, config: &ResolvedConfig) -> Option<PnpmOverrideState> {
        for diagnostic in self.diagnostics {
            match diagnostic {
                OverrideReadDiagnostic::MalformedWorkspaceYaml { yaml_path, error } => {
                    crate::analyze::unused_catalog::report_malformed_pnpm_workspace_yaml(
                        &config.root,
                        &yaml_path,
                        error,
                    );
                }
                OverrideReadDiagnostic::Override(diagnostic) => {
                    record_override_diagnostics(config, vec![diagnostic]);
                }
            }
        }
        self.state
    }
}

/// Read every override source and the lockfiles, without a record of a
/// diagnostic. The state is `None` when no source carries any entries.
pub(super) fn read_pnpm_override_state(
    config: &ResolvedConfig,
    workspaces: &[WorkspaceInfo],
) -> OverrideStateRead {
    let mut diagnostics = Vec::new();
    let state = read_override_sources(config, workspaces, &mut diagnostics);
    OverrideStateRead { state, diagnostics }
}

fn read_override_sources(
    config: &ResolvedConfig,
    workspaces: &[WorkspaceInfo],
    diagnostics: &mut Vec<OverrideReadDiagnostic>,
) -> Option<PnpmOverrideState> {
    let yaml_path = config.root.join(PNPM_WORKSPACE_FILE);
    let mut workspace_yaml_data = project_file(&config.root, PNPM_WORKSPACE_FILE)
        .and_then(|path| crate::discover::project_read::read_project_file(&config.root, &path))
        .map(|yaml_source| {
            parse_pnpm_workspace_overrides(&yaml_source).unwrap_or_else(|error| {
                diagnostics.push(OverrideReadDiagnostic::MalformedWorkspaceYaml {
                    yaml_path: yaml_path.clone(),
                    error,
                });
                PnpmOverrideData::default()
            })
        })
        .unwrap_or_default();

    let root_pkg_path = config.root.join(ROOT_PACKAGE_JSON);
    let root_pkg_source = PackageJson::read_source(&root_pkg_path).ok();
    let root_manifest: Option<serde_json::Value> = root_pkg_source
        .as_deref()
        .and_then(|source| serde_json::from_str(source).ok());
    let declared = root_manifest
        .as_ref()
        .and_then(DeclaredPackageManager::from_manifest);
    let declared_manager = declared.map(|declared| declared.kind);
    if !workspace_yaml_data.entries.is_empty()
        && let Some(cause) = root_manifest
            .as_ref()
            .and_then(pnpm_workspace_overrides_ignored)
    {
        diagnostics.push(OverrideReadDiagnostic::Override(WorkspaceDiagnostic::new(
            &config.root,
            yaml_path,
            WorkspaceDiagnosticKind::PnpmWorkspaceOverridesIgnored { cause },
        )));
        workspace_yaml_data = PnpmOverrideData::default();
    }
    // pnpm 11 and later do not read the `pnpm` field of `package.json`, so a
    // `pnpm.overrides` entry there has no effect on the install.
    let reads_pnpm_overrides = PackageJsonOverrideReads::for_pnpm_major(
        declared.and_then(DeclaredPackageManager::pnpm_major),
    )
    .pnpm_overrides;
    let mut package_json_data = root_pkg_source
        .as_deref()
        .filter(|_| reads_pnpm_overrides)
        .map(parse_pnpm_package_json_overrides)
        .unwrap_or_default();
    let pnpm_syntax = PnpmOverrideSyntax::for_declared(declared);
    if pnpm_syntax == PnpmOverrideSyntax::Literal {
        reject_dependency_group_keys(&mut workspace_yaml_data);
        reject_dependency_group_keys(&mut package_json_data);
    }
    let npm_package_json_data = root_pkg_source
        .as_deref()
        .map(parse_npm_package_json_overrides)
        .unwrap_or_default();

    // bun's `OverrideMap::parse_append` (src/install/lockfile/OverrideMap.rs)
    // takes the `overrides` property when it exists, whatever its value, and
    // falls through to `resolutions` only when `overrides` is absent, so a
    // manifest with both keys is analyzed for `overrides` alone.
    let manifest_declares_overrides = root_manifest
        .as_ref()
        .is_some_and(|manifest| manifest.get(OVERRIDES_KEY).is_some());
    let uses_bun = uses_bun(declared_manager, &config.root);
    let parsed_bun_resolutions = root_pkg_source
        .as_deref()
        .filter(|_| uses_bun)
        .map(parse_bun_package_json_resolutions)
        .unwrap_or_default();
    let bun_resolutions_shadowed =
        manifest_declares_overrides && !parsed_bun_resolutions.entries.is_empty();
    if bun_resolutions_shadowed {
        diagnostics.push(OverrideReadDiagnostic::Override(WorkspaceDiagnostic::new(
            &config.root,
            root_pkg_path,
            WorkspaceDiagnosticKind::BunResolutionsShadowedByOverrides,
        )));
    }
    let bun_resolutions_data = if manifest_declares_overrides {
        PnpmOverrideData::default()
    } else {
        parsed_bun_resolutions
    };

    if workspace_yaml_data.entries.is_empty()
        && package_json_data.entries.is_empty()
        && npm_package_json_data.entries.is_empty()
        && bun_resolutions_data.entries.is_empty()
    {
        return None;
    }

    let declared_packages = collect_declared_packages(config, workspaces);
    let lockfile_resolution = collect_lockfile_packages(config, declared_manager);

    Some(PnpmOverrideState {
        workspace_yaml_data,
        package_json_data,
        npm_package_json_data,
        bun_resolutions_data,
        declared_packages,
        lockfile_packages: lockfile_resolution.packages,
        unreadable_lockfiles: lockfile_resolution.unreadable_lockfiles,
        transitive_hint: lockfile_resolution.transitive_hint,
        pnpm_syntax,
    })
}

/// pnpm before 12.17.0 cannot parse a key with a dependency-group suffix,
/// so such an entry is a misconfiguration, not a usage question.
fn reject_dependency_group_keys(data: &mut PnpmOverrideData) {
    for entry in &mut data.entries {
        if entry
            .parsed_key
            .as_ref()
            .is_some_and(|key| key.target_dependency_group.is_some())
        {
            entry.parsed_key = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The override read runs on another thread beside the detectors. It
    /// must record no diagnostic itself: `record` records them later on the
    /// analysis thread, in the order of the read.
    #[test]
    fn override_read_defers_its_diagnostics_to_record() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        std::fs::write(
            root.join(ROOT_PACKAGE_JSON),
            r#"{
  "name": "deferred-override-diagnostics",
  "private": true,
  "packageManager": "bun@1.3.2",
  "overrides": { "ws": "^8.21.0" },
  "resolutions": { "absent-pkg": "^1.0.0" }
}"#,
        )
        .expect("write package.json");
        std::fs::write(
            root.join(PNPM_WORKSPACE_FILE),
            "overrides:\n  foo: [broken\n",
        )
        .expect("write pnpm-workspace.yaml");
        let config = fallow_config::FallowConfig::default().resolve(
            root.to_path_buf(),
            fallow_config::OutputFormat::Human,
            1,
            true,
            true,
            None,
        );
        let kinds = || -> Vec<&'static str> {
            fallow_config::workspace_diagnostics_for(root)
                .iter()
                .map(|diagnostic| diagnostic.kind.id())
                .collect()
        };

        let read = read_pnpm_override_state(&config, &[]);
        assert_eq!(kinds(), Vec::<&str>::new(), "the read records nothing");

        let state = read.record(&config);
        assert!(state.is_some(), "the npm overrides are entries");
        assert_eq!(
            kinds(),
            [
                "malformed-pnpm-workspace-yaml",
                "bun-resolutions-shadowed-by-overrides"
            ],
            "record keeps the order of the read"
        );
    }
}
