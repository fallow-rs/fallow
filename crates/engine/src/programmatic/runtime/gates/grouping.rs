//! Grouping infrastructure for `--group-by owner|directory|package`.
//!
//! Partitions `AnalysisResults` into labeled groups by ownership (CODEOWNERS),
//! by first directory component, or by workspace package.

use std::path::{Path, PathBuf};

use crate::health::PathGroup;
use fallow_config::WorkspaceInfo;
pub use fallow_output::grouped_output::ResultGroup;
use fallow_types::results::AnalysisResults;

use crate::codeowners::{self, CodeOwners, NO_SECTION_LABEL, RuleMatch, UNOWNED_LABEL};
use crate::health::HealthGroupResolver;
use fallow_output::GroupByMode;

/// Ownership resolver for `--group-by`.
///
/// Owns the `CodeOwners` data when grouping by owner, avoiding lifetime
/// complexity in the report context.
pub enum OwnershipResolver {
    /// Group by CODEOWNERS file (first owner, last matching rule).
    Owner(CodeOwners),
    /// Group by first directory component.
    Directory,
    /// Group by workspace package (monorepo).
    Package(PackageResolver),
    /// Group by GitLab CODEOWNERS section name (`[Section]` headers).
    Section(CodeOwners),
}

/// Resolves file paths to workspace package names via longest-prefix matching.
///
/// Stores workspace roots as paths relative to the project root so that
/// resolution works with the relative paths passed to `OwnershipResolver::resolve`.
pub struct PackageResolver {
    /// `(relative_root, package_name)` sorted by path length descending.
    workspaces: Vec<(PathBuf, String)>,
}

const ROOT_PACKAGE_LABEL: &str = "(root)";

impl PackageResolver {
    /// Build a resolver from discovered workspace info.
    ///
    /// Workspace roots are stored relative to `project_root` and sorted by path
    /// length descending so the first match is always the most specific prefix.
    pub fn new(project_root: &Path, workspaces: &[WorkspaceInfo]) -> Self {
        let mut ws: Vec<(PathBuf, String)> = workspaces
            .iter()
            .map(|w| {
                let rel = w.root.strip_prefix(project_root).unwrap_or(&w.root);
                (rel.to_path_buf(), w.name.clone())
            })
            .collect();
        ws.sort_by_key(|b| std::cmp::Reverse(b.0.as_os_str().len()));
        Self { workspaces: ws }
    }

    /// Find the workspace package that owns `rel_path`, or `"(root)"` if none match.
    fn resolve(&self, rel_path: &Path) -> &str {
        self.workspaces
            .iter()
            .find(|(root, _)| rel_path.starts_with(root))
            .map_or(ROOT_PACKAGE_LABEL, |(_, name)| name.as_str())
    }
}

impl OwnershipResolver {
    /// Resolve the group key for a file path (relative to project root).
    pub fn resolve(&self, rel_path: &Path) -> String {
        self.group_of(rel_path).key.to_string()
    }

    /// Resolve the group key and the section owners of a path in one lookup.
    pub fn group_of<'a>(&'a self, rel_path: &'a Path) -> PathGroup<'a> {
        let unowned = PathGroup {
            key: UNOWNED_LABEL,
            section_owners: None,
        };
        match self {
            Self::Owner(co) => co.owner_of(rel_path).map_or(unowned, |owner| PathGroup {
                key: owner,
                section_owners: None,
            }),
            Self::Directory => PathGroup {
                key: codeowners::directory_group(rel_path),
                section_owners: None,
            },
            Self::Package(pr) => PathGroup {
                key: pr.resolve(rel_path),
                section_owners: None,
            },
            Self::Section(co) => match co.match_path(rel_path) {
                Some(m) if m.owner.is_some() => PathGroup {
                    key: m.section.unwrap_or(NO_SECTION_LABEL),
                    section_owners: Some(m.section_owners),
                },
                _ => unowned,
            },
        }
    }

    /// Resolve the group key and matching rule for a path.
    ///
    /// Returns `(owner, Some(pattern))` for Owner mode,
    /// `(directory, None)` for Directory/Package mode,
    /// `(section, Some(pattern))` for Section mode (pattern is the raw
    /// CODEOWNERS pattern from the last matching rule).
    pub fn resolve_with_rule(&self, rel_path: &Path) -> (String, Option<String>) {
        match self {
            Self::Owner(co) => match co.match_path(rel_path) {
                Some(RuleMatch {
                    owner: Some(owner),
                    pattern,
                    ..
                }) => (owner.to_string(), Some(pattern.to_string())),
                _ => (UNOWNED_LABEL.to_string(), None),
            },
            Self::Directory => (codeowners::directory_group(rel_path).to_string(), None),
            Self::Package(pr) => (pr.resolve(rel_path).to_string(), None),
            Self::Section(co) => match co.match_path(rel_path) {
                Some(m) if m.owner.is_some() => (
                    m.section.unwrap_or(NO_SECTION_LABEL).to_string(),
                    Some(m.pattern.to_string()),
                ),
                _ => (UNOWNED_LABEL.to_string(), None),
            },
        }
    }

    /// Label for the grouping mode (used in JSON `grouped_by` field).
    pub fn mode_label(&self) -> &'static str {
        match self {
            Self::Owner(_) => "owner",
            Self::Directory => "directory",
            Self::Package(_) => "package",
            Self::Section(_) => "section",
        }
    }

    /// Look up the section default owners for a group key.
    ///
    /// Returns `Some` only in Section mode, for a path that an owning rule
    /// matches. The slice is empty for a rule before the first section
    /// header. Used to emit the `owners` metadata array in grouped JSON
    /// output.
    fn section_owners_of<'a>(&'a self, rel_path: &'a Path) -> Option<&'a [String]> {
        self.group_of(rel_path).section_owners
    }
}

impl HealthGroupResolver for OwnershipResolver {
    fn mode_label(&self) -> &'static str {
        OwnershipResolver::mode_label(self)
    }

    fn group_of<'a>(&'a self, rel_path: &'a std::path::Path) -> PathGroup<'a> {
        OwnershipResolver::group_of(self, rel_path)
    }
}

/// Partition analysis results into groups by ownership or directory.
///
/// Each finding is assigned to a group by extracting its primary file path
/// and resolving the group key via the `OwnershipResolver`.
/// Returns groups sorted alphabetically by key, with `(unowned)` last.
pub fn group_analysis_results(
    results: &AnalysisResults,
    root: &Path,
    resolver: &OwnershipResolver,
) -> Vec<ResultGroup> {
    let is_section_mode = matches!(resolver, OwnershipResolver::Section(_));
    fallow_output::grouped_output::group_analysis_results_with(
        results,
        |path| {
            let rel = path.strip_prefix(root).unwrap_or(path);
            resolver.resolve(rel)
        },
        |path| {
            let rel = path.strip_prefix(root).unwrap_or(path);
            resolver.section_owners_of(rel).map(<[String]>::to_vec)
        },
        is_section_mode,
    )
}

/// Load the data that the requested grouping needs.
pub fn resolve_grouping(
    group_by: Option<GroupByMode>,
    root: &Path,
    codeowners_path: Option<&str>,
    workspace_patterns: &[String],
    ignore_workspaces: &fallow_config::IgnoreWorkspacesMatcher,
) -> Result<Option<OwnershipResolver>, String> {
    let Some(mode) = group_by else {
        return Ok(None);
    };
    match mode {
        GroupByMode::Owner => match crate::codeowners::CodeOwners::load(root, codeowners_path) {
            Ok(co) => Ok(Some(OwnershipResolver::Owner(co))),
            Err(e) => Err(e),
        },
        GroupByMode::Section => match crate::codeowners::CodeOwners::load(root, codeowners_path) {
            Ok(co) => {
                if co.has_sections() {
                    Ok(Some(OwnershipResolver::Section(co)))
                } else {
                    Err(
                        "--group-by section requires a GitLab-style CODEOWNERS file \
                         with `[Section]` headers. This CODEOWNERS has no sections; \
                         use --group-by owner instead."
                            .to_owned(),
                    )
                }
            }
            Err(e) => Err(e),
        },
        GroupByMode::Directory => Ok(Some(OwnershipResolver::Directory)),
        GroupByMode::Package => {
            let workspaces = crate::discover::discover_workspace_packages_with_ignores(
                root,
                workspace_patterns,
                ignore_workspaces,
            );
            if workspaces.is_empty() {
                Err(
                    "--group-by package requires a monorepo with workspace packages \
                     (package.json workspaces, pnpm-workspace.yaml, tsconfig references, \
                     or \"workspaces.patterns\" in the fallow config). \
                     For single-package projects try --group-by directory instead."
                        .to_owned(),
                )
            } else {
                Ok(Some(OwnershipResolver::Package(PackageResolver::new(
                    root,
                    &workspaces,
                ))))
            }
        }
    }
}

use crate::duplication::{DuplicationReport, EngineCloneMetadata};
use fallow_output::duplication_output::DuplicationGrouping;
pub(crate) fn for_config(
    mode: GroupByMode,
    config: &fallow_config::ResolvedConfig,
) -> Result<OwnershipResolver, fallow_output::ProgrammaticError> {
    resolve_grouping(
        Some(mode),
        &config.root,
        config.codeowners.as_deref(),
        &config.workspace_patterns,
        &config.ignore_workspaces,
    )
    .map_err(|message| fallow_output::ProgrammaticError::new(message, 2).with_context("group_by"))?
    .ok_or_else(|| fallow_output::ProgrammaticError::new("missing group resolver", 2))
}
/// Build the grouped duplication payload from a project-level report.
///
/// Aggregation is performed BEFORE any `--top` truncation so per-group stats
/// reflect the full group, not just the rendered top-N.
pub fn build_duplication_grouping(
    report: &DuplicationReport,
    root: &Path,
    resolver: &OwnershipResolver,
) -> DuplicationGrouping<EngineCloneMetadata> {
    fallow_output::grouped_output::build_duplication_grouping_with::<EngineCloneMetadata, _>(
        report,
        resolver.mode_label(),
        |path| resolver.resolve(path.strip_prefix(root).unwrap_or(path)),
        &crate::duplication::CloneFingerprintSet::from_groups(&report.clone_groups),
    )
}

/// Resolve the group key for a single path (for per-result tagging in SARIF/CodeClimate).
pub fn resolve_owner(path: &Path, root: &Path, resolver: &OwnershipResolver) -> String {
    resolver.resolve(path.strip_prefix(root).unwrap_or(path))
}

use fallow_output::runtime_output::DeadCodeProgrammaticOutput;
use fallow_output::{CheckEnvelope, ProgrammaticError};

pub(crate) fn group_check(
    output: &mut DeadCodeProgrammaticOutput,
    mode: Option<GroupByMode>,
    config: &fallow_config::ResolvedConfig,
) -> Result<(), ProgrammaticError> {
    if let Some(mode) = mode {
        let resolver = for_config(mode, config)?;
        let groups = group_analysis_results(&output.output.results, &output.root, &resolver);
        output.grouping = Some(fallow_output::runtime_output::CheckGrouping {
            mode,
            groups: groups.into(),
            config_fixable: output.config_fixable,
        });
    }
    Ok(())
}

pub(crate) fn serialize_grouped(
    output: fallow_output::CheckOutput,
    root: &Path,
    envelope: CheckEnvelope,
    grouping: &fallow_output::runtime_output::CheckGrouping,
    telemetry_analysis_run_id: Option<&str>,
) -> Result<serde_json::Value, ProgrammaticError> {
    let report = fallow_output::json_output::serialize_grouped_check_json(
        fallow_output::json_output::GroupedCheckJsonOutputInput {
            envelope,
            package_baselines: output.package_baselines,
            baseline_staleness: output.baseline_staleness,
            gate_outcomes: output.gate_outcomes,
            request_outcomes: output.request_outcomes,
            finding_id_query: output.finding_id_query,
            groups: &grouping.groups,
            original: &output.results,
            root,
            elapsed: std::time::Duration::from_millis(output.elapsed_ms.0),
            grouped_by: grouping.mode,
            config_fixable: grouping.config_fixable,
            meta: output.meta,
            workspace_diagnostics: output.workspace_diagnostics,
            next_steps: output.next_steps,
            telemetry_analysis_run_id,
        },
    )
    .map_err(|error| ProgrammaticError::new(error.to_string(), 2).with_context("group_by"))?;
    Ok(crate::programmatic::runtime_json::with_regression_status(
        report,
    ))
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use fallow_types::output_dead_code::*;
    use fallow_types::results::*;

    use super::*;
    use crate::codeowners::CodeOwners;

    fn root() -> PathBuf {
        PathBuf::from("/root")
    }

    fn unused_file(path: &str) -> UnusedFileFinding {
        UnusedFileFinding::with_actions(UnusedFile {
            path: PathBuf::from(path),
        })
    }

    fn unlisted_dep(name: &str, sites: Vec<ImportSite>) -> UnlistedDependencyFinding {
        UnlistedDependencyFinding::with_actions(UnlistedDependency {
            package_name: name.to_string(),
            imported_from: sites,
        })
    }

    fn import_site(path: &str) -> ImportSite {
        ImportSite {
            path: PathBuf::from(path),
            line: 1,
            col: 0,
        }
    }

    #[test]
    fn groups_unused_files_by_directory() {
        let mut results = AnalysisResults::default();
        results.unused_files.push(unused_file("/root/src/a.ts"));
        results.unused_files.push(unused_file("/root/lib/b.ts"));

        let groups = group_analysis_results(&results, &root(), &OwnershipResolver::Directory);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].key, "lib");
        assert_eq!(groups[1].key, "src");
    }

    #[test]
    fn groups_dependencies_with_empty_locations_as_unowned() {
        let mut results = AnalysisResults::default();
        results
            .unlisted_dependencies
            .push(unlisted_dep("react", vec![]));

        let groups = group_analysis_results(&results, &root(), &OwnershipResolver::Directory);
        assert_eq!(groups[0].key, UNOWNED_LABEL);
        assert_eq!(groups[0].results.unlisted_dependencies.len(), 1);
    }

    #[test]
    fn groups_dependencies_by_first_import_site() {
        let mut results = AnalysisResults::default();
        results.unlisted_dependencies.push(unlisted_dep(
            "react",
            vec![import_site("/root/app/page.ts")],
        ));

        let groups = group_analysis_results(&results, &root(), &OwnershipResolver::Directory);
        assert_eq!(groups[0].key, "app");
    }

    #[test]
    fn owner_grouping_uses_codeowners() {
        let co = CodeOwners::parse("/src/ @frontend\n").unwrap();
        let resolver = OwnershipResolver::Owner(co);
        let mut results = AnalysisResults::default();
        results.unused_files.push(unused_file("/root/src/a.ts"));
        results
            .unused_files
            .push(unused_file("/root/docs/readme.md"));

        let groups = group_analysis_results(&results, &root(), &resolver);
        assert_eq!(groups[0].key, "@frontend");
        assert_eq!(groups[1].key, UNOWNED_LABEL);
    }

    #[test]
    fn sorts_by_finding_count_then_key() {
        let mut results = AnalysisResults::default();
        results.unused_files.push(unused_file("/root/src/a.ts"));
        results.unused_files.push(unused_file("/root/app/a.ts"));
        results.unused_files.push(unused_file("/root/app/b.ts"));

        let groups = group_analysis_results(&results, &root(), &OwnershipResolver::Directory);
        assert_eq!(groups[0].key, "app");
        assert_eq!(groups[1].key, "src");
    }

    #[test]
    fn resolve_owner_returns_codeowner() {
        let co = CodeOwners::parse("/src/ @frontend\n").unwrap();
        let resolver = OwnershipResolver::Owner(co);
        let owner = resolve_owner(Path::new("/root/src/file.ts"), &root(), &resolver);
        assert_eq!(owner, "@frontend");
    }

    #[test]
    fn mode_label_matches_group_by_flag() {
        assert_eq!(OwnershipResolver::Directory.mode_label(), "directory");
        let pr = PackageResolver {
            workspaces: vec![(PathBuf::from("packages/a"), "a".to_string())],
        };
        assert_eq!(OwnershipResolver::Package(pr).mode_label(), "package");
        let co = CodeOwners::parse("[Docs]\n/docs/ @docs\n").unwrap();
        assert_eq!(OwnershipResolver::Section(co).mode_label(), "section");
    }

    #[test]
    fn section_group_carries_merged_owners() {
        let resolver = OwnershipResolver::Section(
            CodeOwners::parse("* @root\n[Team] @alice\nsrc/a/\n[Team] @bob\nsrc/b/\n!src/b/gen/\n")
                .unwrap(),
        );
        let merged = ["@alice".to_string(), "@bob".to_string()];
        for path in ["src/a/x.ts", "src/b/x.ts"] {
            let group = resolver.group_of(Path::new(path));
            assert_eq!(group.key, "Team", "{path}");
            assert_eq!(group.section_owners, Some(&merged[..]), "{path}");
        }
        let root_rule = resolver.group_of(Path::new("README.md"));
        assert_eq!(root_rule.key, NO_SECTION_LABEL);
        assert_eq!(root_rule.section_owners, Some(&[][..]));
        let excluded = resolver.group_of(Path::new("src/b/gen/x.ts"));
        assert_eq!(excluded.key, UNOWNED_LABEL);
        assert_eq!(excluded.section_owners, None);
        assert_eq!(
            resolver.resolve_with_rule(Path::new("src/b/x.ts")),
            ("Team".to_string(), Some("src/b/".to_string()))
        );
    }

    #[test]
    fn group_of_matches_resolve_in_each_mode() {
        let resolvers = [
            OwnershipResolver::Owner(CodeOwners::parse("src/ @team\n").unwrap()),
            OwnershipResolver::Directory,
            OwnershipResolver::Package(PackageResolver {
                workspaces: vec![(PathBuf::from("packages/a"), "a".to_string())],
            }),
        ];
        for resolver in &resolvers {
            for path in ["src/x.ts", "docs/readme.md", "packages/a/index.ts"] {
                let group = resolver.group_of(Path::new(path));
                assert_eq!(group.key, resolver.resolve(Path::new(path)), "{path}");
                assert_eq!(group.section_owners, None, "{path}");
            }
        }
        assert_eq!(
            resolvers[0].group_of(Path::new("docs/readme.md")).key,
            UNOWNED_LABEL
        );
    }
}
