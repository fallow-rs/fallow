const isReExportUse = (use) => use.role.includes("re-export");

const structuralWitnessPath = (use) =>
  use.role === "structural-call"
    ? (use.via?.find((hop) => hop.relation === "structural-flow")?.path ?? "")
    : undefined;

const sameFileBucket = (kept, use) => {
  if (kept.path !== use.path) return false;
  const keptWitness = structuralWitnessPath(kept);
  const useWitness = structuralWitnessPath(use);
  // Keep distinct witness files for a structural call so a reachable witness
  // survives even when another witness lives in an unreachable test file.
  return keptWitness === undefined && useWitness === undefined ? true : keptWitness === useWitness;
};

// The client credits a use only from a reachable file that reads the binding.
// One item for each file lets a capped result still show such a file.
const recordFileUse = (evidence, use, limit) => {
  const index = evidence.findIndex((kept) => sameFileBucket(kept, use));
  if (index === -1) {
    if (evidence.length < limit) evidence.push(use);
    return;
  }
  if (isReExportUse(evidence[index]) && !isReExportUse(use)) evidence[index] = use;
};

/**
 * Adds one reference to the bounded evidence of a query.
 * A `symbol-use` query keeps one item for each file. Other queries keep the first items.
 */
export const recordBoundedUse = (evidence, use, operation, limit) => {
  if (operation === "symbol-use") {
    recordFileUse(evidence, use, limit);
  } else if (evidence.length < limit) {
    evidence.push(use);
  }
};
