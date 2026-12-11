// Project-level resolution failures and program-reuse tracking for semantic queries.
// Per-project candidate decision counters are computed by the native client from
// final reconciled decisions.

import { REASON_PRIORITY } from "./gap-reasons.mjs";

const compareText = (left, right) => Buffer.compare(Buffer.from(left), Buffer.from(right));

export const ownerConfigs = (owners) =>
  [...new Set(owners.map(({ state }) => state.config))].toSorted(compareText);

export const combineOmissions = (omissions) => {
  const counts = new Map();
  for (const omission of omissions.filter((entry) => entry.count > 0)) {
    counts.set(omission.reason_code, (counts.get(omission.reason_code) ?? 0) + omission.count);
  }
  return [...counts].map(([reason_code, count]) => ({ reason_code, count }));
};

export const compareOmissions = (left, right) =>
  (REASON_PRIORITY.get(left.reason_code) ?? 10) - (REASON_PRIORITY.get(right.reason_code) ?? 10) ||
  compareText(left.reason_code, right.reason_code);

export const projectStateReason = (state) => state.reason_code ?? "blocking-diagnostics";

export const unavailableProjectOmissions = (states) =>
  combineOmissions(
    states
      .filter((state) => state.status !== "complete")
      .map((state) => ({ reason_code: projectStateReason(state), count: 1 })),
  );

export const unavailableProjectReason = (states) => {
  if (states.length === 0) return "no-project";
  return (
    unavailableProjectOmissions(states).toSorted(compareOmissions)[0]?.reason_code ?? "no-project"
  );
};

const recordFailedOwner = (state) => {
  if (state.reason_code === null) {
    state.reason_code = "unknown-symbol";
  }
  if (state.status === "complete") {
    state.status = "unavailable";
  }
};

export const recordProjectOutcomes = (queries, resolvedByQuery) => {
  for (const query of queries) {
    if (query.operation !== "symbol-use") continue;
    const resolved = resolvedByQuery.get(query.id);
    if (resolved === undefined) continue;
    const failedStates = new Set((resolved.failedOwners ?? []).map(({ state }) => state));
    failedStates.forEach(recordFailedOwner);
  }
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
