// Per-project outcome accounting and program-reuse tracking for semantic queries.

const PROJECT_FAILURE_REASONS = new Set([
  "no-project",
  "ambiguous-project",
  "blocking-diagnostics",
  "svelte-virtual-module-exports",
  "unknown-symbol",
  "incomplete-project-coverage",
]);

const CROSS_PROJECT_OMISSIONS = new Set(["unknown-symbol", "incomplete-project-coverage"]);

const projectStateReason = (state) => state.reason_code ?? "blocking-diagnostics";

const recordAbstainedProjectOutcome = (state, result) => {
  state.abstained_count += 1;
  if (!PROJECT_FAILURE_REASONS.has(result?.reasonCode)) return;
  if (state.reason_code !== null) return;
  state.reason_code =
    result === undefined || result.reasonCode === null ? "unsupported-syntax" : result.reasonCode;
};

const recordProjectOutcome = (state, query, result) => {
  state.candidate_count += 1;
  if (result.assertion === "confirmed-used") {
    state.confirmed_used_count += 1;
    return;
  }
  if (result.assertion === "contract-preserved") {
    state.contract_preserved_count += 1;
    return;
  }
  if (result.assertion === "confirmed-no-static-references") {
    state.no_static_references_count += 1;
    if (
      result.data.closed_world_eligible &&
      result.data.edit_blockers.length === 0 &&
      query.symbol.declarationKind === "class_method"
    ) {
      state.fix_eligible_count += 1;
    }
    return;
  }
  if (result.status === "complete") {
    state.unresolved_count += 1;
    return;
  }
  recordAbstainedProjectOutcome(state, result);
};

const markUnavailableProject = (state) => {
  state.status = "unavailable";
};

const hasAbstainedSemanticQuery = (state) =>
  state.status === "complete" && state.abstained_count > 0;

// A surviving owner resolved the symbol itself, so omissions caused only by
// another project must not mark this project unavailable.
const resolvedOwnerOutcome = (result) => {
  if (result.status === "complete") return result;
  const ownOmissions = (result.omissions ?? []).filter(
    ({ reason_code }) => !CROSS_PROJECT_OMISSIONS.has(reason_code),
  );
  if (ownOmissions.length === 0) {
    return { ...result, status: "complete", reasonCode: null };
  }
  return { ...result, reasonCode: ownOmissions[0].reason_code };
};

const recordFailedOwnerOutcome = (state, reasonCode) => {
  state.candidate_count += 1;
  recordAbstainedProjectOutcome(state, { reasonCode });
};

const recordQueryProjectOutcome = (query, resolvedByQuery, resultsByQuery) => {
  if (query.operation !== "symbol-use") return;
  const resolved = resolvedByQuery.get(query.id);
  if (resolved === undefined) return;
  const result = resultsByQuery.get(query.id);
  const failedStates = [...new Set((resolved.failedOwners ?? []).map(({ state }) => state))];
  failedStates.forEach((state) => recordFailedOwnerOutcome(state, "unknown-symbol"));
  const incompleteStates = [
    ...new Set((resolved.incompleteOwners ?? []).map(({ state }) => state)),
  ];
  incompleteStates.forEach((state) => recordFailedOwnerOutcome(state, projectStateReason(state)));
  if (resolved.ownerContexts) {
    const ownerResult = resolvedOwnerOutcome(result);
    const resolvedStates = [...new Set(resolved.ownerContexts.map(({ state }) => state))];
    resolvedStates.forEach((state) => recordProjectOutcome(state, query, ownerResult));
    return;
  }
  if (failedStates.length === 0 && incompleteStates.length === 0 && resolved.state) {
    recordProjectOutcome(resolved.state, query, result);
  }
};

export const recordProjectOutcomes = (states, queries, resolvedByQuery, results) => {
  const resultsByQuery = new Map(results.map((result) => [result.queryId, result]));
  queries.forEach((query) => recordQueryProjectOutcome(query, resolvedByQuery, resultsByQuery));
  states.filter(hasAbstainedSemanticQuery).forEach(markUnavailableProject);
};

export const recordProgramReuse = (states, graphStates, queries, resolvedByQuery) => {
  const graphQueryCount = queries.filter(
    ({ operation }) => operation === "api-surface" || operation === "type-coupling",
  ).length;
  const graphProjectSet = new Set(graphStates.map(({ project }) => project));
  for (const state of states) {
    let queryCount = graphProjectSet.has(state.project) ? graphQueryCount : 0;
    for (const query of queries) {
      if (!query.symbol) continue;
      const resolved = resolvedByQuery.get(query.id);
      if (
        resolved?.ownerContexts?.some(({ project }) => project === state.project) ||
        resolved?.completeLoadingProjects?.has(state.project)
      ) {
        queryCount += 1;
      }
    }
    state.program_reused = queryCount > 1;
  }
};
