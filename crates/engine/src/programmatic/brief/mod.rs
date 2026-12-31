//! Assemble review evidence for the audit brief on each host.
mod focus;
pub mod guardrail_scope;
pub mod score;
pub mod security_scan;
pub mod weakening;
use crate::module_graph::{
    ExportSearchGapPaths, FocusFileFactsPaths, ImpactClosurePaths, PartitionOrderPaths,
    TestReachPaths,
};
use fallow_output::{
    CoordinationGapFact, DiffTriage, GraphFacts, ImpactClosureFacts, PartitionFacts,
    ReviewBriefSchemaVersion, ReviewDeltas, ReviewEffort, ReviewUnitFact, RiskClass,
    StandardReviewBriefOutput as ReviewBriefOutput,
};
use fallow_types::results::AnalysisResults;
use focus::build_focus_map;
pub use focus::reconcile_runtime_focus;
use rustc_hash::{FxHashMap, FxHashSet};

/// Evidence from the retained graph. The graph itself can be dropped before rendering.
pub struct ReviewCheck<'a> {
    /// Resolved project settings.
    pub config: &'a fallow_config::ResolvedConfig,
    /// Findings in the selected workspace.
    pub results: &'a AnalysisResults,
    /// How configuration files reference exports.
    pub trace_provenance: &'a crate::trace::TraceProvenance,
    /// Affected consumers outside the diff.
    pub impact_closure: &'a Option<ImpactClosurePaths>,
    /// Files that usually change together.
    pub co_change_gaps: &'a [fallow_output::CoChangeGapFact],
    /// Churn over the audit window.
    pub brief_churn: &'a Option<crate::churn::ChurnResult>,
    /// Counts from an optional mutation report.
    pub brief_mutation_survivors: Option<&'a [score::FocusFileCount]>,
    /// Ordered review units.
    pub partition_order: &'a Option<PartitionOrderPaths>,
    /// Graph evidence per file in the change.
    pub focus_facts: Option<&'a [FocusFileFactsPaths]>,
    /// Consumers missed by a literal search.
    pub search_gaps: Option<&'a [ExportSearchGapPaths]>,
    /// Test coverage by changed export.
    pub test_reach: &'a Option<TestReachPaths>,
    /// Exports present at the merge base.
    pub test_reach_base_exports: Option<&'a FxHashMap<String, FxHashSet<String>>>,
}

/// Inputs of a deterministic audit brief.
#[derive(Default)]
pub struct ReviewInput<'a> {
    /// Size of the selected change set.
    pub changed_files_count: usize,
    /// Graph evidence for the change.
    pub check: Option<ReviewCheck<'a>>,
    /// Complexity and runtime observations.
    pub health: Option<&'a fallow_output::HealthReport>,
    /// Differences from the base snapshot.
    pub review_deltas: Option<ReviewDeltas>,
    /// Changes to the project safeguards.
    pub weakening_signals: Vec<fallow_output::WeakeningSignal>,
    /// Reviewers and recent changes.
    pub routing: Option<fallow_output::RoutingFacts>,
    /// Ownership by package and file.
    pub ownership: Option<fallow_output::OwnershipFacts>,
    /// Decisions that need review.
    pub decision_surface: Option<fallow_output::DecisionSurface>,
    /// Changes to selected entry points.
    pub critical_entries: Option<fallow_output::CriticalEntriesReport>,
    /// Branching changes for the accounting set.
    pub branching: Option<fallow_output::BranchingReport>,
    /// Functions that no longer exceed a threshold.
    pub cleared_complexity: Option<fallow_output::ClearedComplexityReport>,
}
/// A file count at or above which a changeset is classified [`RiskClass::High`].
pub const RISK_HIGH_FILES: usize = 20;
/// A net-line count at or above which a changeset is classified
/// [`RiskClass::High`].
pub const RISK_HIGH_LINES: i64 = 500;
/// A file count at or above which a changeset is classified
/// [`RiskClass::Medium`].
pub const RISK_MEDIUM_FILES: usize = 5;
/// A net-line count at or above which a changeset is classified
/// [`RiskClass::Medium`].
pub const RISK_MEDIUM_LINES: i64 = 100;

/// The honest-scope note stamped on every coordination-gap entry (ADR-001).
pub const COORDINATION_GAP_NOTE: &str = "syntactic attention pointer, not a correctness proof";

/// Classify a changeset's risk purely from its size. `net_lines` is consulted
/// when diff evidence is available.
#[must_use]
pub fn classify_risk(files: usize, net_lines: Option<i64>) -> RiskClass {
    let lines = net_lines.unwrap_or(0).abs();
    if files >= RISK_HIGH_FILES || lines >= RISK_HIGH_LINES {
        RiskClass::High
    } else if files >= RISK_MEDIUM_FILES || lines >= RISK_MEDIUM_LINES {
        RiskClass::Medium
    } else {
        RiskClass::Low
    }
}

/// Map a [`RiskClass`] to the suggested reviewer effort.
#[must_use]
pub fn review_effort_for(risk: RiskClass) -> ReviewEffort {
    match risk {
        RiskClass::Low => ReviewEffort::Glance,
        RiskClass::Medium => ReviewEffort::Review,
        RiskClass::High => ReviewEffort::DeepDive,
    }
}

/// Build the Stage 0 triage facts from the audit result.
#[must_use]
pub fn build_triage(
    result: &ReviewInput<'_>,
    diff_index: Option<&fallow_output::DiffIndex>,
) -> DiffTriage {
    let files = result.changed_files_count;
    let hunks = diff_index.map(fallow_output::DiffIndex::hunk_count);
    let net_lines = diff_index.map(fallow_output::DiffIndex::net_lines);
    let risk_class = classify_risk(files, net_lines);
    DiffTriage {
        files,
        hunks,
        net_lines,
        risk_class,
        review_effort: review_effort_for(risk_class),
    }
}

/// Derive the Stage 1 graph facts from the analysis results plus the impact
/// closure.
///
/// `boundaries_touched` is the deduped, sorted boundary-violation zone set.
/// `exports_added` / `api_width_delta` stay stubbed until the export-surface
/// delta. The set of modules the changed code reaches is Stage 3's impact
/// closure, which owns both its magnitude and its paths.
#[must_use]
pub fn derive_graph_facts(results: &AnalysisResults) -> GraphFacts {
    let mut zones: FxHashSet<String> = FxHashSet::default();
    for finding in &results.boundary_violations {
        zones.insert(finding.violation.from_zone.clone());
        zones.insert(finding.violation.to_zone.clone());
    }
    let mut boundaries_touched: Vec<String> = zones.into_iter().collect();
    boundaries_touched.sort();

    GraphFacts {
        exports_added: 0,
        exports_removed: 0,
        api_width_delta: 0,
        boundaries_touched,
    }
}

/// Build the Stage 3 impact-closure facts from the audit result's retained
/// closure (computed on the brief path). Returns an empty closure when no graph
/// was retained (the closure is `None`).
#[must_use]
fn build_impact_closure_facts(
    result: &ReviewInput<'_>,
    diff_index: Option<&fallow_output::DiffIndex>,
) -> ImpactClosureFacts {
    let mut facts = build_graph_impact_closure_facts(result, diff_index);
    if let Some(check) = result.check.as_ref() {
        facts.set_co_change_gaps(check.co_change_gaps);
    }
    facts
}

/// The graph part of the Stage 3 facts: affected set, coordination gaps and
/// the literal-search gap.
fn build_graph_impact_closure_facts(
    result: &ReviewInput<'_>,
    diff_index: Option<&fallow_output::DiffIndex>,
) -> ImpactClosureFacts {
    let Some(closure) = result
        .check
        .as_ref()
        .and_then(|c| c.impact_closure.as_ref())
    else {
        return ImpactClosureFacts::default();
    };
    let coordination_gap = closure
        .coordination_gap
        .iter()
        .map(|gap| CoordinationGapFact {
            changed_file: gap.changed_file.clone(),
            consumer_file: gap.consumer_file.clone(),
            consumed_symbols: gap.consumed_symbols.clone(),
            note: COORDINATION_GAP_NOTE.to_string(),
        })
        .collect();
    let mut facts = ImpactClosureFacts::new(&closure.affected_not_shown, coordination_gap);
    facts.search_gap = build_search_gap_facts(result, diff_index);
    facts
}

/// Build the literal-search gap facts: the `missed` and `renamed` consumers of
/// each export whose declaration statement overlaps an added diff line.
/// Returns `None` when no diff is known or no such consumer exists.
fn build_search_gap_facts(
    result: &ReviewInput<'_>,
    diff_index: Option<&fallow_output::DiffIndex>,
) -> Option<fallow_output::SearchGapFacts> {
    use fallow_types::trace::SearchVisibility;

    let diff_index = diff_index?;
    let gaps = result.check.as_ref()?.search_gaps?;
    let mut exports: Vec<fallow_output::ExportSearchGapFact> = gaps
        .iter()
        .filter(|gap| {
            let key = diff_index.key_for_root_relative(&gap.file);
            let (start, end) = gap.declaration_lines;
            diff_index.range_overlaps_added(&key, u64::from(start), u64::from(end))
        })
        .map(|gap| {
            let mut consumers: Vec<&crate::module_graph::ConsumerSearchGapPaths> =
                gap.consumers.iter().collect();
            consumers.sort_by(|a, b| {
                let missed = |c: &crate::module_graph::ConsumerSearchGapPaths| {
                    c.check.visibility != SearchVisibility::Missed
                };
                missed(a)
                    .cmp(&missed(b))
                    .then_with(|| a.consumer_file.cmp(&b.consumer_file))
            });
            fallow_output::ExportSearchGapFact {
                file: gap.file.clone(),
                export_name: gap.export_name.clone(),
                line: gap.line,
                total: consumers.len(),
                consumers: consumers
                    .into_iter()
                    .take(fallow_output::SEARCH_GAP_CONSUMER_CAP)
                    .map(|consumer| fallow_output::SearchGapConsumerFact {
                        consumer_file: consumer.consumer_file.clone(),
                        line: consumer.check.line,
                        search_visibility: consumer.check.visibility,
                        reason: consumer.check.reason,
                        search_as: consumer.check.search_as.clone(),
                    })
                    .collect(),
            }
        })
        .collect();
    if exports.is_empty() {
        return None;
    }
    exports.sort_by(|a, b| a.file.cmp(&b.file).then_with(|| a.line.cmp(&b.line)));
    Some(fallow_output::SearchGapFacts {
        total: exports.iter().map(|export| export.total).sum(),
        exports,
    })
}

/// The test reach class of one changed export.
fn classify_test_reach(
    check: &ReviewCheck<'_>,
    has_tests: bool,
    export: &crate::module_graph::ExportTestReachPaths,
) -> fallow_output::TestReachClass {
    use crate::module_graph::ExportTestReach;
    use fallow_output::TestReachClass;

    if !has_tests {
        return TestReachClass::NoneFile;
    }
    if export.literal_value
        && check
            .trace_provenance
            .is_config_export(std::path::Path::new(&export.file), &export.export_name)
    {
        return TestReachClass::Framework;
    }
    match export.reach {
        ExportTestReach::Direct => TestReachClass::Direct,
        ExportTestReach::Transitive => TestReachClass::Transitive,
        ExportTestReach::MockedOnly => TestReachClass::MockedOnly,
        ExportTestReach::None => TestReachClass::None,
        ExportTestReach::NoneFile => TestReachClass::NoneFile,
    }
}

/// Build the test reach facts: how tests reach each value export whose
/// declaration statement overlaps an added diff line. Returns `None` when no
/// diff is known or the diff changes no value export.
fn build_test_reach_facts(
    result: &ReviewInput<'_>,
    diff_index: Option<&fallow_output::DiffIndex>,
) -> Option<fallow_output::TestReachFacts> {
    use crate::module_graph::TestMaskingState;
    use fallow_output::{
        ExportTestReachFact, TEST_REACH_EXPORT_CAP, TEST_REACH_FILE_CAP, TestReachClass,
        TestReachCounts, TestReachFacts, TestReachMasking, TestReachStatus,
    };

    let diff_index = diff_index?;
    let check = result.check.as_ref()?;
    let reach = check.test_reach.as_ref()?;
    let mut counts = TestReachCounts::default();
    let mut rows: Vec<ExportTestReachFact> = Vec::new();
    let mut total = 0usize;
    for export in &reach.exports {
        let key = diff_index.key_for_root_relative(&export.file);
        let (start, end) = export.declaration_lines;
        if !diff_index.range_overlaps_added(&key, u64::from(start), u64::from(end)) {
            continue;
        }
        total += 1;
        let class = classify_test_reach(check, reach.has_tests, export);
        counts.add(class);
        if !reach.has_tests || matches!(class, TestReachClass::Direct | TestReachClass::Framework) {
            continue;
        }
        let change = export_change(check.test_reach_base_exports, diff_index, &key, export);
        let mocked = class == TestReachClass::MockedOnly;
        let tests = (mocked && !export.tests.is_empty()).then_some(&export.tests);
        rows.push(ExportTestReachFact {
            file: export.file.clone(),
            export_name: export.export_name.clone(),
            line: export.line,
            reach: class,
            change,
            tests: tests.map(|tests| tests.iter().take(TEST_REACH_FILE_CAP).cloned().collect()),
            tests_total: tests.map(Vec::len),
            test_changed: tests.map(|tests| {
                tests
                    .iter()
                    .any(|test| diff_index.changes_path(&diff_index.key_for_root_relative(test)))
            }),
            mocked_targets: mocked.then(|| {
                export
                    .mocked_targets
                    .iter()
                    .take(TEST_REACH_FILE_CAP)
                    .cloned()
                    .collect()
            }),
        });
    }
    if total == 0 {
        return None;
    }
    rows.sort_by(|a, b| {
        a.reach
            .cmp(&b.reach)
            .then_with(|| a.change.cmp(&b.change))
            .then_with(|| a.file.cmp(&b.file))
            .then_with(|| a.line.cmp(&b.line))
            .then_with(|| a.export_name.cmp(&b.export_name))
    });
    let exports_omitted = rows.len().saturating_sub(TEST_REACH_EXPORT_CAP);
    rows.truncate(TEST_REACH_EXPORT_CAP);
    Some(TestReachFacts {
        status: if reach.has_tests {
            TestReachStatus::Measured
        } else {
            TestReachStatus::NoTests
        },
        masking: match reach.masking {
            TestMaskingState::Active => TestReachMasking::Active,
            TestMaskingState::NoMocks => TestReachMasking::NoMocks,
            TestMaskingState::Capped => TestReachMasking::Capped,
        },
        total,
        counts,
        exports: rows,
        exports_omitted,
        e2e_runner: reach.has_e2e_runner,
    })
}

/// Label a changed export `new` or `modified`.
///
/// An export is `new` only when it did not exist before the change: the file
/// did not export the name at the base of the diff. So a one-line edit, a
/// full rewrite and a moved declaration are `modified`, while a new export, a
/// renamed export and an export of a new file are `new`. A renamed file is
/// compared with its path before the rename.
///
/// When git could not read the base version of the file, the label falls
/// back to the diff lines: `new` when every line of the declaration is an
/// added line. This fallback cannot tell a one-line edit from a new export.
#[expect(
    clippy::implicit_hasher,
    reason = "The engine passes FxHash collections from the audit graph."
)]
pub fn export_change(
    base_exports: Option<&FxHashMap<String, FxHashSet<String>>>,
    diff_index: &fallow_output::DiffIndex,
    key: &str,
    export: &crate::module_graph::ExportTestReachPaths,
) -> fallow_output::ExportChange {
    use fallow_output::ExportChange;
    if let Some(names) = base_exports.and_then(|base| base.get(&export.file)) {
        return if names.contains(&export.export_name) {
            ExportChange::Modified
        } else {
            ExportChange::New
        };
    }
    let (start, end) = export.declaration_lines;
    if (start..=end).all(|line| diff_index.line_is_added(key, u64::from(line))) {
        ExportChange::New
    } else {
        ExportChange::Modified
    }
}

/// Build the Stage 2 partition facts from the audit result's retained
/// partition+order (computed on the brief path). Returns an empty partition when
/// no graph was retained (the partition is `None`).
#[must_use]
fn build_partition_facts(result: &ReviewInput<'_>) -> PartitionFacts {
    let Some(partition) = result
        .check
        .as_ref()
        .and_then(|c| c.partition_order.as_ref())
    else {
        return PartitionFacts::default();
    };
    let units = partition
        .units
        .iter()
        .map(|unit| ReviewUnitFact {
            module_dir: unit.module_dir.clone(),
            files: unit.files.clone(),
        })
        .collect();
    PartitionFacts {
        units,
        order: partition.order.clone(),
        independent_slices: partition.independent_slices.clone(),
    }
}

/// Assemble the structured [`ReviewBriefOutput`] with optional diff evidence.
/// The caller owns diff discovery so this reusable builder stays pure.
#[must_use]
pub fn assemble(
    result: ReviewInput<'_>,
    diff_index: Option<&fallow_output::DiffIndex>,
) -> ReviewBriefOutput {
    let triage = build_triage(&result, diff_index);
    let mut result = result;
    let deltas = result.review_deltas.take().unwrap_or_default();
    let mut graph_facts = result.check.as_ref().map_or_else(
        || GraphFacts {
            exports_added: 0,
            exports_removed: 0,
            api_width_delta: 0,
            boundaries_touched: Vec::new(),
        },
        |check| derive_graph_facts(check.results),
    );
    let added = deltas.public_api_added.len();
    let removed = deltas.public_api_removed.len();
    graph_facts.exports_added = added;
    graph_facts.exports_removed = removed;
    graph_facts.api_width_delta =
        i64::try_from(added).unwrap_or(i64::MAX) - i64::try_from(removed).unwrap_or(i64::MAX);
    let partition = build_partition_facts(&result);
    let impact_closure = build_impact_closure_facts(&result, diff_index);
    let focus = build_focus_map(&result, &deltas, diff_index);
    let test_reach = build_test_reach_facts(&result, diff_index);
    ReviewBriefOutput {
        branching: result.branching,
        cleared_complexity: result.cleared_complexity,
        test_reach,
        schema_version: ReviewBriefSchemaVersion::default(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        command: "audit-brief".to_string(),
        triage,
        graph_facts,
        partition,
        impact_closure,
        focus,
        deltas,
        weakening: result.weakening_signals,
        routing: result.routing.unwrap_or_default(),
        ownership: result.ownership,
        decisions: result.decision_surface.unwrap_or_default(),
        critical_entries: result.critical_entries,
    }
}

/// Build the informational audit header and project the attribution fields.
///
/// # Errors
///
/// Returns an error when the supplied evidence does not serialize.
pub fn render(
    brief: ReviewBriefOutput,
    header: fallow_output::audit_output::AuditJsonHeaderInput,
    sections: fallow_output::ReviewBriefSubtractSections,
) -> Result<serde_json::Value, serde_json::Error> {
    use fallow_output::audit_output::{attach_audit_wire_attribution, build_review_brief_header};
    let mut value = fallow_output::build_review_brief_json_output(
        brief,
        build_review_brief_header(header),
        sections,
    )?;
    attach_audit_wire_attribution(&mut value);
    Ok(value)
}
/// Collect exported names at the merge base for test reach classification.
pub fn compute_brief_test_reach_base_exports(
    root: &std::path::Path,
    base_ref: &str,
    reach: &crate::module_graph::TestReachPaths,
    diff_index: &fallow_output::DiffIndex,
) -> Option<FxHashMap<String, FxHashSet<String>>> {
    if !reach.has_tests {
        return None;
    }
    let mut files: Vec<(String, String)> = Vec::new();
    for export in &reach.exports {
        // The rows keep the file order of the graph, so the rows of one file
        // are adjacent.
        if files.last().is_some_and(|(head, _)| *head == export.file) {
            continue;
        }
        let base = diff_index
            .old_path_for_root_relative(&export.file)
            .map_or_else(|| export.file.clone(), std::borrow::Cow::into_owned);
        files.push((export.file.clone(), base));
    }
    Some(crate::audit::audit_run::export_names_at_base(
        root, base_ref, &files,
    ))
}

/// Scope note on every co-change gap fact.
const CO_CHANGE_GAP_NOTE: &str = "history evidence, not a proof that the partner must change";

/// Find the changed files whose hidden change-coupling partner is outside the diff.
#[expect(
    clippy::implicit_hasher,
    reason = "The engine passes FxHash collections from the audit graph."
)]
pub fn co_change_gaps(
    root: &std::path::Path,
    config: &fallow_config::ResolvedConfig,
    graph: Option<&crate::module_graph::RetainedModuleGraph>,
    churn: Option<&crate::churn::ChurnResult>,
    ws_roots: Option<&crate::workspace_scope::WorkspaceScope>,
    changed_files: &rustc_hash::FxHashSet<std::path::PathBuf>,
) -> Vec<fallow_output::CoChangeGapFact> {
    use crate::change_coupling as coupling;
    let (Some(graph), Some(churn)) = (graph, churn) else {
        return Vec::new();
    };
    if churn.shallow_clone {
        return Vec::new();
    }
    let links = coupling::StaticLinkIndex::from_retained_graph(graph);
    let settings = coupling::ChangeCouplingSettings::from(&config.health.change_coupling);
    let mut analysis = coupling::analyze_change_history(&churn.commits, &links, &settings);
    let ignore_set = coupling::health_ignore_set(&config.health.ignore);
    let scope = coupling::PairScope {
        root,
        ignore_set: &ignore_set,
        ws_roots,
        diff_index: None,
    };
    analysis
        .hidden_pairs
        .retain(|pair| scope.contains(&pair.path_a, &pair.path_b));
    let relative = |path: &std::path::Path| {
        path.strip_prefix(root)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/")
    };
    coupling::co_change_gaps(&analysis, changed_files)
        .into_iter()
        .map(|gap| fallow_output::CoChangeGapFact {
            changed_file: relative(&gap.changed),
            partner_file: relative(&gap.partner),
            shared_revisions: gap.shared_revisions,
            degree: gap.degree,
            note: CO_CHANGE_GAP_NOTE.to_owned(),
        })
        .collect()
}
