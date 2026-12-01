const display = (value) => (value === null || value === undefined ? "n/a" : value);

export const percentile = (values, ratio) => {
  if (values.length === 0) return null;
  const sorted = values.toSorted((left, right) => left - right);
  const index = (sorted.length - 1) * ratio;
  const lower = Math.floor(index);
  const upper = Math.ceil(index);
  if (lower === upper) return sorted[lower];
  const value = sorted[lower] + (sorted[upper] - sorted[lower]) * (index - lower);
  return Math.round(value * 1_000) / 1_000;
};

const addReasonCount = (counts, [reason, count]) => {
  if (!Number.isFinite(count)) return counts;
  counts[reason] = (counts[reason] ?? 0) + count;
  return counts;
};

export const aggregateReasonCounts = (runs) => {
  const entries = runs.flatMap((run) => Object.entries(run.reason_counts ?? {}));
  const counts = entries.reduce(addReasonCount, {});
  return Object.fromEntries(
    Object.entries(counts).toSorted(([left], [right]) => left.localeCompare(right)),
  );
};

const collectPhase = (byPhase, [phase, duration]) => {
  if (!Number.isFinite(duration)) return byPhase;
  const values = byPhase.get(phase) ?? [];
  values.push(duration);
  byPhase.set(phase, values);
  return byPhase;
};

export const aggregatePhaseTimings = (runs) => {
  const entries = runs.flatMap((run) => Object.entries(run.phase_timings_ms ?? {}));
  const byPhase = entries.reduce(collectPhase, new Map());
  return Object.fromEntries(
    [...byPhase.entries()]
      .toSorted(([left], [right]) => left.localeCompare(right))
      .map(([phase, values]) => [
        phase,
        { median: percentile(values, 0.5), p95: percentile(values, 0.95) },
      ]),
  );
};

export const safeRatio = (numerator, denominator) =>
  denominator === 0 ? null : Math.round((numerator / denominator) * 1_000_000) / 1_000_000;

export const typeAwareResolutionCounts = (projects) =>
  projects.reduce(
    (
      totals,
      { type_aware: globalTypeAware, baseline_type_aware: typeAware = globalTypeAware },
    ) => ({
      abstainedCount: totals.abstainedCount + (typeAware?.abstained_count ?? 0),
      unresolvedCount: totals.unresolvedCount + (typeAware?.unresolved_count ?? 0),
      blockingDiagnosticsCount:
        totals.blockingDiagnosticsCount +
        (typeAware?.abstention_reasons?.blocking_diagnostics ?? 0),
    }),
    { abstainedCount: 0, unresolvedCount: 0, blockingDiagnosticsCount: 0 },
  );

/**
 * Splits the confirmation yield by type evidence. `confirmation_yield` keeps its meaning over all
 * candidates. Candidates in a program with blocking diagnostics (missing dependencies, which the
 * corpus does not install, or TypeScript 7 configuration incompatibility) measure the fixture
 * environment, not semantic ability, so the gated
 * `checked_confirmation_yield` excludes them. Separate gates bound their share and require a
 * minimum count of checked candidates, so the ratio cannot rise because more projects block.
 */
export const typeEvidenceCoverage = (correctConfirmedCount, candidateCount, counts) => {
  const checkedCandidateCount = candidateCount - counts.blockingDiagnosticsCount;
  const noTypeEvidenceCount = counts.abstainedCount + counts.unresolvedCount;
  return {
    correct_confirmed_count: correctConfirmedCount,
    confirmation_yield: safeRatio(correctConfirmedCount, candidateCount),
    checked_candidate_count: checkedCandidateCount,
    checked_confirmation_yield: safeRatio(correctConfirmedCount, checkedCandidateCount),
    blocking_diagnostics_count: counts.blockingDiagnosticsCount,
    blocking_diagnostics_share: safeRatio(counts.blockingDiagnosticsCount, candidateCount),
    no_type_evidence_count: noTypeEvidenceCount,
    no_type_evidence_share: safeRatio(noTypeEvidenceCount, candidateCount),
  };
};

/** Whether every zero-control project has an empty finding population. */
export const zeroControlProjectsClean = (projects) =>
  projects
    .filter(({ role }) => role === "zero-control")
    .every(
      ({ baseline_candidate_count: baseline, refined_candidate_count: refined }) =>
        baseline === 0 && refined === 0,
    );

/** Projects with candidates behind blocking diagnostics, with each blocked program config. */
export const blockedProjects = (projects) =>
  projects
    .map(({ id, type_aware: typeAware, baseline_type_aware: baselineTypeAware = typeAware }) => ({
      project_id: id,
      blocked_candidate_count: baselineTypeAware?.abstention_reasons?.blocking_diagnostics ?? 0,
      programs: (typeAware?.projects ?? [])
        .filter(({ reason_code: reasonCode }) => reasonCode === "blocking-diagnostics")
        .map(({ config, blocking_diagnostic_count: diagnosticCount }) => ({
          config,
          blocking_diagnostic_count: diagnosticCount,
        })),
    }))
    .filter(({ blocked_candidate_count: count }) => count > 0);

const blockedProjectLine = ({ project_id: projectId, blocked_candidate_count: count, programs }) =>
  `- ${projectId}: ${count} blocked candidates; ${programs
    .map(
      ({ config, blocking_diagnostic_count: diagnostics }) =>
        `\`${config}\` (${diagnostics} diagnostics)`,
    )
    .join(", ")}`;

/** Manifest paths that the corpus runs ignore, with the reason for each project. */
export const ignoredPaths = (projects) =>
  projects
    .filter(({ ignore_patterns: patterns }) => patterns !== undefined)
    .map(({ id, ignore_patterns: patterns, ignore_reason: reason }) => ({
      project_id: id,
      patterns,
      reason,
    }));

const ignoredPathLine = ({ project_id: projectId, patterns, reason }) =>
  `- ${projectId}: ${patterns.map((pattern) => `\`${pattern}\``).join(", ")}. ${reason}`;

const ignoredPathSection = (ignored = []) =>
  ignored.length === 0
    ? []
    : ["Paths that both corpus runs ignore:", "", ...ignored.map(ignoredPathLine), ""];

/** Entry files that the corpus runs declare, with the reason for each project. */
export const declaredEntries = (projects) =>
  projects
    .filter(({ entry }) => entry !== undefined)
    .map(({ id, entry, entry_reason: reason }) => ({ project_id: id, entry, reason }));

const declaredEntryLine = ({ project_id: projectId, entry, reason }) =>
  `- ${projectId}: ${entry.map((path) => `\`${path}\``).join(", ")}. ${reason}`;

const declaredEntrySection = (entries = []) =>
  entries.length === 0
    ? []
    : ["Entry files that both corpus runs declare:", "", ...entries.map(declaredEntryLine), ""];

const confirmedUsed = ({ semantic_status: semanticStatus, truth }) =>
  semanticStatus === "confirmed-used" && truth === "used";

const candidateBuckets = (entry) => ({
  key: entry.key,
  buckets: new Set(entry.adjudicated_feature_buckets ?? []),
});

const hasDistinctBuckets = (left, right) =>
  left.key !== right.key &&
  [...left.buckets].some((bucket) => [...right.buckets].some((other) => other !== bucket));

export const summarizeAdjudicatedFeatureBuckets = (entries) => {
  const candidates = entries.filter(confirmedUsed).map(candidateBuckets);
  const buckets = new Set(candidates.flatMap(({ buckets: values }) => [...values]));
  const multiple = candidates.some((left, index) =>
    candidates.slice(index + 1).some((right) => hasDistinctBuckets(left, right)),
  );
  return {
    confirmed_feature_buckets: [...buckets].toSorted(),
    multiple_feature_buckets: multiple,
  };
};

export const renderSummaryMarkdown = (summary) =>
  [
    "# Type-aware corpus summary",
    "",
    `Gate: ${summary.gate.go ? "GO" : "NO-GO"}`,
    "",
    `- Candidates: ${summary.accuracy.candidate_count}`,
    `- Confirmation precision: ${display(summary.accuracy.confirmation_precision)}`,
    `- Confirmed as used: ${summary.accuracy.correct_confirmed_count} of ${summary.accuracy.candidate_count} candidates (confirmation yield ${display(summary.accuracy.confirmation_yield)})`,
    `- Checked confirmation yield (gate): ${display(summary.accuracy.checked_confirmation_yield)} over ${summary.accuracy.checked_candidate_count} checked candidates`,
    `- Contract-preserved false positives: ${summary.accuracy.contract_preserved_count}`,
    `- Combined safe-resolution yield: ${display(summary.accuracy.safe_resolution_yield)}`,
    `- Independently adjudicated truth coverage: ${display(summary.accuracy.adjudicated_truth_coverage)}`,
    `- Correct-unused retention: ${display(summary.accuracy.correct_unused_retention)}`,
    `- Abstention: ${display(summary.accuracy.abstention)}`,
    `- Candidates behind blocking diagnostics: ${summary.accuracy.blocking_diagnostics_count} (share ${display(summary.accuracy.blocking_diagnostics_share)})`,
    `- Candidates without type evidence (abstained or unresolved): ${summary.accuracy.no_type_evidence_count} (share ${display(summary.accuracy.no_type_evidence_share)})`,
    `- Median marginal CPU overhead: ${display(summary.performance.marginal_overhead_ms.median)} ms`,
    `- P95 marginal CPU overhead (gate): ${display(summary.performance.marginal_overhead_ms.p95)} ms`,
    `- P95 marginal wall overhead: ${display(summary.performance.marginal_wall_overhead_ms?.p95)} ms`,
    `- Independent repositories with confirmed value: ${summary.value.confirmed_repository_count}`,
    `- Semantic buckets with confirmed value: ${summary.value.confirmed_feature_buckets.join(", ") || "none"}`,
    "",
    "No corpus-wide recall is claimed. Indeterminate candidates are excluded from adjudicated accuracy metrics.",
    "",
    "Blocking diagnostics come from missing dependencies, which the corpus does not install, and from TypeScript 7 configuration incompatibility. Candidates in a program with blocking diagnostics have no type evidence and are excluded from the checked confirmation yield:",
    "",
    ...(summary.accuracy.blocked_projects ?? []).map(blockedProjectLine),
    "",
    ...ignoredPathSection(summary.ignored_paths),
    ...declaredEntrySection(summary.declared_entries),
    "Raw machine output and source evidence remain under target/type-aware-corpus and are not tracked.",
    "",
  ].join("\n");

export const requirePublicationGo = (summary, publicationMode, fail) => {
  if (publicationMode !== "verify") return;
  if (summary.gate.go === true) return;
  const failedChecks = Object.entries(summary.gate.checks)
    .filter(([, passed]) => passed !== true)
    .map(([name]) => name)
    .toSorted();
  const detail = ["unknown", failedChecks.join(", ")][Number(failedChecks.length > 0)];
  fail(`publication gate is NO-GO; failed checks: ${detail}`);
};

// The runtime gate compares CPU time of the process tree, because wall time on
// a shared machine depends more on other load than on the change. A platform
// without a CPU sample (Windows) compares wall time.
const gatedTime = (run) => (Number.isFinite(run.cpu_ms) ? run.cpu_ms : run.wall_ms);
const wallTime = (run) => run.wall_ms;

const measuredPairs = (runs, time) => {
  const pairs = new Map();
  runs
    .filter(({ warmup }) => !warmup)
    .forEach((run) => {
      const pair = pairs.get(run.iteration) ?? {};
      pair[run.mode] = time(run);
      pairs.set(run.iteration, pair);
    });
  return [...pairs.values()];
};

/** The clock of the gated overhead: process-tree CPU time when every run has it, else wall time. */
export const overheadClock = (projects) =>
  projects.every(({ runs }) => runs.every((run) => Number.isFinite(run.cpu_ms)))
    ? "process-tree-cpu"
    : "wall";

/** Refined minus baseline time for each measured pair; CPU time by default, wall time with `"wall"`. */
export const pairedOverheads = (projects, clock = "cpu") =>
  projects
    .flatMap(({ runs }) => measuredPairs(runs, clock === "wall" ? wallTime : gatedTime))
    .filter(({ baseline, refined }) =>
      [Number.isFinite(baseline), Number.isFinite(refined)].every(Boolean),
    )
    .map(({ baseline, refined }) => refined - baseline);

const metricAtLeast = (value, threshold) => [value !== null, value >= threshold].every(Boolean);

const metricAtMost = (value, threshold) => [value !== null, value <= threshold].every(Boolean);

export const summaryChecks = (values) => ({
  zero_incorrect_removals: values.incorrectConfirmedCount === 0,
  zero_controls_clean: values.zeroControlsClean,
  multiple_repositories: values.confirmedProjectCount >= 2,
  multiple_feature_buckets: values.featureBucketValue.multiple_feature_buckets,
  deterministic_output: values.determinismRuns >= 2,
  focused_cases: values.focusedCasesPassed,
  confirmation_precision: metricAtLeast(
    values.confirmationPrecision,
    values.thresholds.minimum_confirmation_precision,
  ),
  checked_confirmation_yield: metricAtLeast(
    values.coverage.checked_confirmation_yield,
    values.thresholds.minimum_checked_confirmation_yield,
  ),
  checked_candidates: metricAtLeast(
    values.coverage.checked_candidate_count,
    values.thresholds.minimum_checked_candidates,
  ),
  correct_unused_retention: metricAtLeast(
    values.correctUnusedRetention,
    values.thresholds.minimum_correct_unused_retention,
  ),
  abstention: metricAtMost(values.abstention, values.thresholds.maximum_abstention),
  blocking_diagnostics_share: metricAtMost(
    values.coverage.blocking_diagnostics_share,
    values.thresholds.maximum_blocking_diagnostics_share,
  ),
  marginal_overhead: metricAtMost(
    values.marginalOverheadP95,
    values.thresholds.maximum_p95_marginal_overhead_ms,
  ),
  refined_rss:
    values.platform === "win32"
      ? true
      : metricAtMost(values.refinedRssP95, values.thresholds.maximum_p95_refined_rss_kb),
  independent_signoff: [
    values.isObject(values.independentSignoff),
    Object(values.independentSignoff).verdict === "approved",
  ].every(Boolean),
});
