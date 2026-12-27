//! Duplication result types exposed through the engine boundary.

use std::path::{Path, PathBuf};

use fallow_config::DuplicationConfig;
use fallow_types::discover::DiscoveredFile;
use rustc_hash::FxHashSet;

pub use crate::clone_metadata::EngineCloneMetadata;
pub use crate::results::DuplicationAnalysis;
use crate::workspace_scope::WorkspaceScope;

#[path = "duplication_detector/mod.rs"]
mod detector;

#[cfg(test)]
pub(crate) use detector::token_types;
pub(crate) use detector::types;

pub(crate) use detector::DUPLICATION_DEFAULT_IGNORES;

/// Detector internals re-exported for the engine's own benches and
/// integration tests; not part of the supported engine API surface.
#[doc(hidden)]
pub use detector::{detect, normalize, tokenize};

/// Engine alias for [`fallow_types::duplication::CloneGroup`].
pub type CloneGroup = fallow_types::duplication::CloneGroup;
/// Engine alias for [`fallow_types::duplication::CloneGroupKind`].
pub type CloneGroupKind = fallow_types::duplication::CloneGroupKind;
/// Engine alias for [`fallow_types::duplication::CloneInstance`].
pub type CloneInstance = fallow_types::duplication::CloneInstance;
/// Engine alias for [`fallow_types::duplication::DefaultIgnoreSkips`].
pub type DefaultIgnoreSkips = fallow_types::duplication::DefaultIgnoreSkips;
/// Engine alias for [`fallow_types::duplication::DuplicationReport`].
pub type DuplicationReport = fallow_types::duplication::DuplicationReport;
/// Engine alias for [`fallow_types::duplication::DuplicationStats`].
pub type DuplicationStats = fallow_types::duplication::DuplicationStats;

pub use fallow_output::{CarriedCounters, CloneCoverage, CorpusTotals, IgnoredCloneGroup};

pub use detector::{
    CloneFingerprintKey, CloneFingerprintSet, FINGERPRINT_PREFIX, clone_fingerprint,
    clone_fingerprints,
};
pub(crate) use detector::{
    clone_identity, dominant_identifier, group_refactoring_suggestion, is_unparsed_collision_key,
};

/// Refresh clone-family and mirrored-directory fields after clone groups change.
pub fn refresh_clone_families(report: &mut DuplicationReport, root: &Path) {
    report.clone_families = detector::families::group_into_families(&report.clone_groups, root);
    report.mirrored_directories =
        detector::families::detect_mirrored_directories(&report.clone_families, root);
}

/// Rebuild the fields that a scope filter invalidates: clone families,
/// mirrored directories, statistics and the report order.
///
/// A scope filter (`--changed-since`, `--workspace`, a diff) narrows the corpus,
/// so `stats` describes the narrowed corpus after this call. A presentation cap
/// such as `--top` must not call this.
pub(crate) fn refresh_scoped_report(report: &mut DuplicationReport, root: &Path) {
    refresh_clone_families(report, root);
    if let Some(profile) = &mut report.test_harness_profile {
        let kept_files: rustc_hash::FxHashSet<&Path> = report
            .clone_groups
            .iter()
            .chain(&report.near_clone_groups)
            .flat_map(|group| {
                group
                    .instances
                    .iter()
                    .map(|instance| instance.file.as_path())
            })
            .collect();
        profile
            .mixed_test_files
            .retain(|file| kept_files.contains(file.as_path()));
    }
    report.stats = recompute_stats(report);
    if let Some(profile) = &mut report.test_harness_profile {
        profile.stats = duplication_stats(
            &profile.clone_groups,
            CorpusTotals::of(&profile.stats),
            CarriedCounters {
                clone_families: 0,
                clone_groups_below_min_occurrences: profile
                    .stats
                    .clone_groups_below_min_occurrences,
                clone_groups_below_test_minimum: profile.stats.clone_groups_below_test_minimum,
                clone_groups_ignored: profile.stats.clone_groups_ignored,
                near_candidates_skipped: profile.stats.near_candidates_skipped,
            },
        );
    }
    report.sort();
}

/// The clone count and percentage before a display limit. A disabled rule
/// has no measurement, even when the report still has marker findings.
#[derive(Clone, Copy)]
pub enum CloneMeasurement {
    /// Audit uses its own verdict and has no standalone clone gates.
    Audit,
    /// The rule is off or excluded.
    Skipped {
        /// Only a configured threshold has a gate to skip.
        has_threshold: bool,
    },
    /// The run checked clone groups.
    Checked {
        /// Groups at error severity after warning promotion.
        errors: usize,
        /// Percentage of duplicated lines.
        percentage: f64,
        /// Configured limit, if any.
        threshold: Option<f64>,
    },
}

/// A path override can enable the rule even when the project default is off.
pub(crate) fn clones_disabled(config: &fallow_config::ResolvedConfig) -> bool {
    use fallow_config::Severity;
    config.rules.code_duplication == Severity::Off
        && !config.overrides.iter().any(|entry| {
            entry
                .rules
                .code_duplication
                .is_some_and(|level| level != Severity::Off)
        })
}

/// Whether [`apply_clone_severities`] can remove a clone group. A group goes
/// only when the level of each copy is `off`, so a rule or an override must
/// have that level. The check reads no paths, so it is also true when a later
/// override enables the rule again. Audit keeps every group.
#[must_use]
pub fn clone_severities_can_remove_groups(
    config: &fallow_config::ResolvedConfig,
    command: fallow_config::CommandKind,
) -> bool {
    use fallow_config::Severity;
    command != fallow_config::CommandKind::Audit
        && (config.rules.code_duplication == Severity::Off
            || config
                .overrides
                .iter()
                .any(|entry| entry.rules.code_duplication == Some(Severity::Off)))
}

/// Settings that control the clone gates for one run.
#[derive(Clone, Copy)]
pub struct CloneGatePolicy {
    /// Audit uses its own verdict.
    pub command: fallow_config::CommandKind,
    /// Rules selected for the duplication section.
    pub selected: fallow_types::rules::RuleSet,
    /// Maximum percentage of duplicated lines, if set.
    pub threshold: Option<f64>,
    /// Promote warnings to errors.
    pub promote: bool,
}

/// Apply the gate policy after baseline and scope filters and before `--top`.
pub fn measure_clones(
    report: &mut DuplicationReport,
    config: &fallow_config::ResolvedConfig,
    policy: CloneGatePolicy,
    diagnostics: &mut Vec<fallow_config::WorkspaceDiagnostic>,
) -> CloneMeasurement {
    use fallow_config::{WorkspaceDiagnostic, WorkspaceDiagnosticKind};
    use fallow_types::output_dead_code::EffectiveSeverity;
    let CloneGatePolicy {
        command,
        selected,
        threshold,
        promote,
    } = policy;
    apply_duplication_marker_severities(report, config, promote);
    if command == fallow_config::CommandKind::Audit {
        return CloneMeasurement::Audit;
    }
    filter_rules(report, selected, &config.root);
    let disabled = clones_disabled(config);
    if disabled && threshold.is_some() {
        diagnostics.push(
            WorkspaceDiagnostic::new(
                &config.root,
                config.root.clone(),
                WorkspaceDiagnosticKind::DuplicationThresholdSkipped,
            )
            .into_root_relative(&config.root),
        );
    }
    if disabled || !selected.contains(fallow_types::rules::Rule::CodeDuplication) {
        return CloneMeasurement::Skipped {
            has_threshold: threshold.is_some(),
        };
    }
    let mut errors = 0;
    for group in &mut report.clone_groups {
        if promote {
            group.effective_severity = Some(EffectiveSeverity::Error);
        }
        errors += usize::from(group.effective_severity == Some(EffectiveSeverity::Error));
    }
    CloneMeasurement::Checked {
        errors,
        percentage: report.stats.duplication_percentage,
        threshold,
    }
}

/// Keep only findings selected for the duplication command.
fn filter_rules(
    report: &mut DuplicationReport,
    selected: fallow_types::rules::RuleSet,
    root: &Path,
) {
    use fallow_types::rules::Rule;
    if !selected.contains(Rule::CodeDuplication) {
        report.retain_groups(|_| false);
        refresh_scoped_report(report, root);
    }
    if !selected.contains(Rule::StaleSuppression) {
        report.stale_suppressions.clear();
    }
    if !selected.contains(Rule::InvalidSuppressionMarker) {
        report.range_marker_problems.clear();
    }
}

/// Statistics of `groups`, with every instance of each group, against
/// `totals`.
#[must_use]
fn duplication_stats(
    groups: &[CloneGroup],
    totals: CorpusTotals,
    carried: CarriedCounters,
) -> DuplicationStats {
    let mut coverage = CloneCoverage::default();
    for group in groups {
        coverage.add_group(&group.instances, group.token_count);
    }
    coverage.into_stats(totals, carried)
}

/// The scope of one duplication run, as the surface resolved it.
///
/// Every field is optional. A field that is `None` does not narrow the run.
#[derive(Debug, Clone, Copy)]
pub struct DuplicationScope<'a> {
    /// The resolved change scope: a global changed-file set or the
    /// configured package baselines.
    pub changes: Option<&'a crate::change_scope::ChangeScope>,
    /// A unified diff. Finding paths resolve against the report root.
    pub diff: Option<&'a fallow_output::DiffIndex>,
    /// `--workspace`, `--changed-workspaces` and a positional path.
    pub workspace_roots: Option<&'a WorkspaceScope>,
}

/// Narrow a duplication report to the scope of the run.
///
/// The CLI, the programmatic API and the MCP typed path call this one function,
/// so a scope narrows the same way on every surface. Each filter keeps a clone
/// group when at least one instance is in scope, and keeps every instance of
/// that group: a reviewer sees the full clone family. The filters run in this
/// order: changed files, the diff, the workspace roots.
pub fn apply_scope(report: &mut DuplicationReport, scope: &DuplicationScope<'_>, root: &Path) {
    if let Some(changes) = scope.changes {
        changes.retain_duplication(report, root);
    }
    if let Some(diff) = scope.diff {
        crate::diff_scope::filter_duplication_by_diff(report, diff, root);
    }
    if let Some(roots) = scope.workspace_roots {
        filter_to_workspaces(report, roots, root);
    }
}

/// Keep only the clone groups with at least one instance in the workspace
/// scope.
///
/// The full cross-workspace index is still built, so a group can hold an
/// instance in the selected workspace and one in another workspace. The group
/// stays whole: the documented rule is that a group is in scope when one of
/// its instances is. Clone families, statistics and the order are rebuilt from
/// the groups that stay.
pub fn filter_to_workspaces(report: &mut DuplicationReport, scope: &WorkspaceScope, root: &Path) {
    report.retain_groups(|group| {
        group
            .instances
            .iter()
            .any(|instance| scope.contains(&instance.file))
    });
    report
        .range_marker_problems
        .retain(|finding| scope.contains(&finding.path));
    report
        .stale_suppressions
        .retain(|finding| scope.contains(&finding.path));
    refresh_scoped_report(report, root);
}

/// Keep only the `n` highest-ranked clone groups (`--top`).
///
/// `stats` keeps describing the corpus the run measured. Truncation is a
/// presentation choice, so rewriting `clone_groups` or `clone_instances` from
/// the truncated array would put two scopes in one object next to the
/// untouched `files_with_clones` and `duplication_percentage`. Consumers read
/// the shown and omitted split from `DuplicationReport::clone_groups_shown`
/// and `clone_groups_omitted`.
///
/// `mirrored_directories` also keeps describing the measured corpus. The
/// pair check needs every clone instance of a file, so the truncated groups
/// cannot rebuild it.
pub fn apply_top(report: &mut DuplicationReport, n: usize, root: &Path) {
    report.sort();
    report.clone_groups.truncate(n);
    report.near_clone_groups.truncate(n);
    if let Some(profile) = &mut report.test_harness_profile {
        profile.clone_groups.truncate(n);
        profile.near_clone_groups.truncate(n);
    }
    report.clone_families = detector::families::group_into_families(&report.clone_groups, root);
    report.sort();
}

/// Recompute duplication statistics after clone groups have been filtered.
///
/// Uses [`CloneCoverage`], as the detector does, so overlapping clone
/// instances do not inflate the duplicated line count.
///
/// `clone_families` is read from `report.clone_families`, so a scope filter
/// must call [`refresh_clone_families`] before this. A presentation cap such
/// as `--top` must not call this at all: it truncates the arrays while `stats`
/// keeps describing the corpus the run measured.
#[must_use]
pub(crate) fn recompute_stats(report: &DuplicationReport) -> DuplicationStats {
    let carried = CarriedCounters {
        clone_families: report.clone_families.len(),
        clone_groups_below_min_occurrences: report.stats.clone_groups_below_min_occurrences,
        clone_groups_below_test_minimum: report.stats.clone_groups_below_test_minimum,
        clone_groups_ignored: report.stats.clone_groups_ignored,
        near_candidates_skipped: report.stats.near_candidates_skipped,
    };
    let totals = CorpusTotals::of(&report.stats);
    let mut coverage = CloneCoverage::default();
    for group in &report.clone_groups {
        coverage.add_group(
            group
                .instances
                .iter()
                .filter(|instance| !report.is_excluded_from_production_coverage(&instance.file)),
            group.token_count,
        );
    }
    coverage.into_stats(totals, carried)
}

/// Compare JS/TS sources for audit-safe reuse of the current analysis at base.
///
/// Token kinds retain identifiers, ordinary literal values, canonical regex
/// pattern/flags, and the cooked static text of templates. Regex token kinds
/// normalize flag order and template token kinds omit the raw spelling of
/// their text, so the raw source spans of both must also match.
/// Whole-template comparison conservatively rejects formatting changes inside
/// interpolation expressions. The boolean is forwarded as tokenizer `skip_imports`.
#[must_use]
pub(crate) fn source_token_kinds_equivalent(
    path: &Path,
    current: &str,
    base: &str,
    cross_language: bool,
) -> bool {
    let current_tokens = detector::tokenize::tokenize_file(path, current, cross_language);
    let base_tokens = detector::tokenize::tokenize_file(path, base, cross_language);
    if current_tokens.tokens.len() != base_tokens.tokens.len() {
        return false;
    }
    current_tokens
        .tokens
        .iter()
        .zip(base_tokens.tokens.iter())
        .all(|(current_token, base_token)| {
            if current_token.kind != base_token.kind {
                return false;
            }
            if matches!(
                current_token.kind,
                detector::tokenize::TokenKindRef::TemplateLiteral(_)
                    | detector::tokenize::TokenKindRef::RegExpLiteral(_)
            ) {
                return match (
                    current.get(current_token.span.start as usize..current_token.span.end as usize),
                    base.get(base_token.span.start as usize..base_token.span.end as usize),
                ) {
                    (Some(current_literal), Some(base_literal)) => current_literal == base_literal,
                    _ => false,
                };
            }
            true
        })
}

/// Whether two versions of a JS/TS file have the same syntax tree.
///
/// Positions, ordinary comments and whitespace outside JSX text do not count.
/// Parentheses and `/* #__PURE__ */` comments are part of the tree. The
/// duplication tokenizer gives no token for some syntax, such as `?.`, `!`, a
/// `#private` name or a class member modifier. That syntax can change the
/// findings of a file, so equal tokens do not prove that a finding exists at
/// the base. A file with a syntax error is not equivalent.
#[must_use]
pub(crate) fn source_programs_equivalent(path: &Path, current: &str, base: &str) -> bool {
    use fallow_extract::parse_bounded_for_file;
    use oxc_allocator::Allocator;
    use oxc_parser::{ParseOptions, Parser};
    use oxc_span::{ContentEq, SourceType};

    let Some(source_type) = detector::tokenize::standard_script_source_type(path) else {
        return false;
    };
    // The parse of a `.js` file does not read JSX, and extraction then parses
    // the file again as JSX.
    let jsx_type = (source_type.is_javascript() && !source_type.is_jsx()).then(SourceType::jsx);
    let options = ParseOptions {
        // A CommonJS file can have a `return` at the top level.
        allow_return_outside_function: true,
        ..ParseOptions::default()
    };
    // The comparison goes as deep as the deepest of the two trees, so it runs
    // inside the nesting guard of both sources.
    parse_bounded_for_file(path, current, || {
        parse_bounded_for_file(path, base, || {
            std::iter::once(source_type)
                .chain(jsx_type)
                .any(|source_type| {
                    let allocator = Allocator::default();
                    let [current, base] = [current, base].map(|source| {
                        Parser::new(&allocator, source, source_type)
                            .with_options(options)
                            .parse()
                    });
                    [&current, &base]
                        .iter()
                        .all(|parsed| !parsed.fatal_error && !parsed.diagnostics.has_errors())
                        && current.program.content_eq(&base.program)
                })
        })
    })
    .flatten()
    .unwrap_or(false)
}

pub use crate::effective_severity::{apply_clone_severities, apply_duplication_marker_severities};

/// `config` with the stale-marker check of clone detection turned off when
/// the `stale-suppression` rule of `project` is `off` for every file.
#[must_use]
pub fn with_stale_marker_check(
    config: &DuplicationConfig,
    project: &fallow_config::ResolvedConfig,
) -> DuplicationConfig {
    DuplicationConfig {
        markdown_sources: project.markdown_sources.clone(),
        check_stale_markers: project.rules.stale_suppressions != fallow_config::Severity::Off
            || !project.overrides.is_empty(),
        ..config.clone()
    }
}

/// Run duplication detection on a discovered file set.
#[must_use]
pub fn find_duplication(
    root: &Path,
    files: &[DiscoveredFile],
    config: &DuplicationConfig,
) -> DuplicationReport {
    detector::find_duplication(root, files, config)
}

/// Run duplication detection and include metadata about built-in ignored files.
#[must_use]
pub fn find_duplication_with_defaults(
    root: &Path,
    files: &[DiscoveredFile],
    config: &DuplicationConfig,
    cache_dir: Option<&Path>,
) -> DuplicationAnalysis {
    detector::detect_duplication(root, files, config, None, cache_dir)
}

/// Like [`find_duplication_with_defaults`], reusing discovery symlink facts.
#[must_use]
pub(crate) fn find_duplication_with_defaults_and_symlinks(
    root: &Path,
    files: &[DiscoveredFile],
    discovered_symlinks: Option<&fallow_types::discover::DiscoveredSymlinks>,
    config: &DuplicationConfig,
    cache_dir: Option<&Path>,
) -> DuplicationAnalysis {
    detector::detect_duplication_sharing_parse_with_delta(&detector::SharedParseDuplicateInput {
        root,
        files,
        config,
        focus_files: None,
        cache_root: cache_dir,
        shared_parse: None,
        delta_slot: None,
        discovered_symlinks,
    })
}

/// Run focused duplication detection and include metadata about built-in ignored files.
#[must_use]
pub(crate) fn find_duplication_touching_files_with_defaults(
    root: &Path,
    files: &[DiscoveredFile],
    discovered_symlinks: Option<&fallow_types::discover::DiscoveredSymlinks>,
    config: &DuplicationConfig,
    changed_files: &[PathBuf],
    cache_dir: Option<&Path>,
) -> DuplicationAnalysis {
    let changed_files = changed_files.iter().cloned().collect::<FxHashSet<_>>();
    detector::detect_duplication_sharing_parse_with_delta(&detector::SharedParseDuplicateInput {
        root,
        files,
        config,
        focus_files: Some(&changed_files),
        cache_root: cache_dir,
        shared_parse: None,
        delta_slot: None,
        discovered_symlinks,
    })
}

pub(crate) use detector::token_cache_corpus_size;
pub use detector::{AuditDupeDeltaSlot, AuditDupeDeltaState, SharedParseTokens};

/// [`find_duplication_with_defaults`], or with `changed_files`
/// [`find_duplication_touching_files_with_defaults`], that takes the tokens
/// of each file from `shared_parse` when the token cache has no entry for
/// it. The report is the same as the report of a run without the store.
#[must_use]
#[cfg(test)]
pub(crate) fn find_duplication_sharing_parse(
    root: &Path,
    files: &[DiscoveredFile],
    config: &DuplicationConfig,
    changed_files: Option<&[PathBuf]>,
    cache_dir: Option<&Path>,
    shared_parse: &SharedParseTokens,
) -> DuplicationAnalysis {
    find_duplication_sharing_parse_with_delta(&SharedParseDuplicationRequest {
        root,
        files,
        discovered_symlinks: None,
        config,
        changed_files,
        cache_dir,
        shared_parse,
        delta_slot: None,
    })
}

/// Inputs for duplication analysis with a shared parse and a delta.
pub(crate) struct SharedParseDuplicationRequest<'a> {
    /// Project root directory.
    pub root: &'a Path,
    /// Discovered files to analyze.
    pub files: &'a [DiscoveredFile],
    /// Optional symlink facts recorded during file discovery.
    pub discovered_symlinks: Option<&'a fallow_types::discover::DiscoveredSymlinks>,
    /// Duplication configuration.
    pub config: &'a DuplicationConfig,
    /// Optional changed-file focus list.
    pub changed_files: Option<&'a [PathBuf]>,
    /// Optional cache directory.
    pub cache_dir: Option<&'a Path>,
    /// Shared parse tokens collected by the dead-code pass.
    pub shared_parse: &'a SharedParseTokens,
    /// Optional slot capturing HEAD's pre-detection corpus for an in-memory
    /// base delta pass.
    pub delta_slot: Option<&'a AuditDupeDeltaSlot>,
}

/// Use the shared parse. Save the tokens from HEAD in `delta_slot` before
/// detection so the base analysis can reuse them.
#[must_use]
pub(crate) fn find_duplication_sharing_parse_with_delta(
    request: &SharedParseDuplicationRequest<'_>,
) -> DuplicationAnalysis {
    let changed_files = request
        .changed_files
        .map(|changed| changed.iter().cloned().collect::<FxHashSet<_>>());
    detector::detect_duplication_sharing_parse_with_delta(&detector::SharedParseDuplicateInput {
        root: request.root,
        files: request.files,
        config: request.config,
        focus_files: changed_files.as_ref(),
        cache_root: request.cache_dir,
        shared_parse: Some(request.shared_parse),
        delta_slot: request.delta_slot,
        discovered_symlinks: request.discovered_symlinks,
    })
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn instance(file: &str, start_line: usize, end_line: usize) -> CloneInstance {
        CloneInstance {
            is_symlink: false,
            file: PathBuf::from(file),
            start_line,
            end_line,
            start_col: 0,
            end_col: 0,
            fragment: String::new(),
            added: None,
            token_end: None,
        }
    }

    fn report(clone_groups: Vec<CloneGroup>) -> DuplicationReport {
        DuplicationReport {
            clone_groups,
            near_clone_groups: Vec::new(),
            clone_families: Vec::new(),
            mirrored_directories: Vec::new(),
            range_marker_problems: Vec::new(),
            stale_suppressions: Vec::new(),
            test_harness_profile: None,
            stats: DuplicationStats {
                total_files: 3,
                total_lines: 100,
                total_tokens: 1_000,
                clone_groups_below_min_occurrences: 4,
                clone_groups_below_test_minimum: 0,
                ..DuplicationStats::default()
            },
        }
    }

    /// The pair check needs every clone instance of a file, so `--top` keeps
    /// the pairs of the measured corpus instead of a rebuild from the kept
    /// groups.
    #[test]
    fn apply_top_keeps_the_mirrored_directories_of_the_measured_corpus() {
        let group = |file: &str| CloneGroup {
            instances: vec![instance(file, 1, 10), instance(file, 20, 29)],
            token_count: 50,
            line_count: 10,
            similarity: None,
            ..Default::default()
        };
        let mut report = report(vec![group("src/a.ts"), group("src/b.ts")]);
        report.mirrored_directories = vec![fallow_types::duplication::MirroredDirectory {
            dir_a: "deno/lib/".to_owned(),
            dir_b: "src/".to_owned(),
            shared_files: vec!["x.ts".to_owned(), "y.ts".to_owned(), "z.ts".to_owned()],
            total_lines: 90,
        }];

        apply_top(&mut report, 1, Path::new(""));

        assert_eq!(report.clone_groups.len(), 1);
        assert_eq!(report.clone_families.len(), 1);
        assert_eq!(report.mirrored_directories.len(), 1);
        assert_eq!(report.mirrored_directories[0].total_lines, 90);
    }

    #[test]
    fn recompute_stats_deduplicates_overlapping_lines_per_file() {
        let report = report(vec![
            CloneGroup {
                instances: vec![instance("src/a.ts", 1, 10), instance("src/b.ts", 20, 24)],
                token_count: 30,
                line_count: 10,
                similarity: None,
                ..Default::default()
            },
            CloneGroup {
                instances: vec![instance("src/a.ts", 5, 12), instance("src/c.ts", 40, 44)],
                token_count: 20,
                line_count: 8,
                similarity: None,
                ..Default::default()
            },
        ]);

        let stats = recompute_stats(&report);

        assert_eq!(stats.total_files, 3);
        assert_eq!(stats.files_with_clones, 3);
        assert_eq!(stats.total_lines, 100);
        assert_eq!(stats.duplicated_lines, 22);
        assert_eq!(stats.total_tokens, 1_000);
        assert_eq!(stats.duplicated_tokens, 50);
        assert_eq!(stats.clone_groups, 2);
        assert_eq!(stats.clone_instances, 4);
        assert!((stats.duplication_percentage - 22.0).abs() < f64::EPSILON);
        assert_eq!(stats.clone_groups_below_min_occurrences, 4);
    }

    #[test]
    fn recompute_stats_handles_zero_total_lines() {
        let mut report = report(vec![CloneGroup {
            instances: vec![instance("src/a.ts", 1, 1)],
            token_count: 5,
            line_count: 1,
            similarity: None,
            ..Default::default()
        }]);
        report.stats.total_lines = 0;

        let stats = recompute_stats(&report);

        assert_eq!(stats.duplicated_lines, 1);
        assert!(stats.duplication_percentage.abs() < f64::EPSILON);
    }

    #[test]
    fn clone_fingerprint_set_delegates_without_leaking_core_type() {
        let groups = vec![CloneGroup {
            instances: vec![
                CloneInstance {
                    fragment: "const value = 1;".to_string(),
                    ..instance("src/a.ts", 1, 1)
                },
                CloneInstance {
                    fragment: "const value = 1;".to_string(),
                    ..instance("src/b.ts", 2, 2)
                },
            ],
            token_count: 5,
            line_count: 1,
            similarity: None,
            ..Default::default()
        }];
        let fingerprints = CloneFingerprintSet::from_groups(&groups);
        let fingerprint = fingerprints.fingerprint_for_group(&groups[0]);

        assert!(fingerprint.starts_with(FINGERPRINT_PREFIX));
        assert!(fingerprints.find_group(&groups, &fingerprint).is_some());
    }

    fn group(instances: Vec<CloneInstance>, token_count: usize) -> CloneGroup {
        CloneGroup {
            instances,
            token_count,
            line_count: 0,
            similarity: None,
            ..Default::default()
        }
    }

    const fn totals(files: usize, lines: usize, tokens: usize) -> CorpusTotals {
        CorpusTotals {
            files,
            lines,
            tokens,
        }
    }

    #[test]
    fn duplication_stats_matches_a_line_set_reference() {
        let groups = vec![
            group(
                vec![instance("src/a.ts", 1, 10), instance("src/a.ts", 5, 12)],
                10,
            ),
            group(
                vec![instance("src/a.ts", 20, 24), instance("src/a.ts", 25, 30)],
                10,
            ),
            group(
                vec![instance("src/a.ts", 40, 60), instance("src/a.ts", 45, 50)],
                10,
            ),
            group(
                vec![instance("src/a.ts", 9, 3), instance("src/d.ts", 9, 3)],
                10,
            ),
            group(
                vec![instance("src/a.ts", 70, 75), instance("src/a.ts", 70, 75)],
                10,
            ),
            group(
                vec![instance("src/b.ts", 1, 4), instance("src/c.ts", 3, 9)],
                10,
            ),
        ];

        let mut covered: FxHashSet<(&Path, usize)> = FxHashSet::default();
        let mut files: FxHashSet<&Path> = FxHashSet::default();
        for group in &groups {
            for instance in &group.instances {
                files.insert(&instance.file);
                for line in instance.start_line..=instance.end_line {
                    covered.insert((&instance.file, line));
                }
            }
        }

        let stats = duplication_stats(
            &groups,
            totals(4, 1_000, 10_000),
            CarriedCounters::default(),
        );

        assert_eq!(stats.duplicated_lines, covered.len());
        assert_eq!(stats.files_with_clones, files.len());
    }

    #[test]
    fn duplication_stats_clamps_tokens_and_guards_zero_lines() {
        let groups = vec![group(
            vec![
                instance("src/a.ts", 1, 5),
                instance("src/b.ts", 1, 5),
                instance("src/c.ts", 1, 5),
            ],
            1_000,
        )];

        let stats = duplication_stats(&groups, totals(3, 0, 500), CarriedCounters::default());

        assert!(stats.duplication_percentage.abs() < f64::EPSILON);
        assert_eq!(stats.duplicated_tokens, 500);
    }

    #[test]
    fn duplication_stats_copies_carried_counters() {
        let carried = CarriedCounters {
            clone_families: 1,
            clone_groups_below_min_occurrences: 2,
            clone_groups_below_test_minimum: 0,
            clone_groups_ignored: 3,
            near_candidates_skipped: 4,
        };

        let stats = duplication_stats(&[], totals(1, 10, 100), carried);

        assert_eq!(stats.clone_families, 1);
        assert_eq!(stats.clone_groups_below_min_occurrences, 2);
        assert_eq!(stats.clone_groups_ignored, 3);
        assert_eq!(stats.near_candidates_skipped, 4);
    }
}
