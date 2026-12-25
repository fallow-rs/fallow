import { createBuildOutputUses } from "./build-output-uses.mjs";
import { createPackageLookup } from "./package-lookup.mjs";
import { createUnresolvedUses } from "./unresolved-uses.mjs";

/**
 * Collect the uses that the checker cannot link to a source declaration, for
 * the edit blockers of the queries.
 */
export const createHiddenUses = (root, states) => {
  const packages = createPackageLookup(root);
  const unresolved = createUnresolvedUses(root, states, packages);
  const buildOutput = createBuildOutputUses(root, states, packages);
  return {
    recordMemberReads: unresolved.recordMemberReads,
    tracksMemberReads: unresolved.tracksMemberReads,
    editBlockers: (query, resolved) => [
      ...buildOutput.editBlockers(query),
      ...unresolved.editBlockers(query, resolved),
    ],
  };
};
