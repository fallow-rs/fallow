import { createBuildOutputUses } from "./build-output-uses.mjs";
import { createPackageLookup } from "./package-lookup.mjs";
import { createUnresolvedUses } from "./unresolved-uses.mjs";

/**
 * Collect the uses that the checker cannot link to a source declaration, for
 * the input gaps and the edit blockers of the queries.
 */
export const createHiddenUses = (root, states) => {
  const packages = createPackageLookup(root);
  const unresolved = createUnresolvedUses(root, states, packages);
  const buildOutput = createBuildOutputUses(root, states, packages);
  return {
    recordMemberReads: unresolved.recordMemberReads,
    tracksMemberReads: unresolved.tracksMemberReads,
    /** The input gaps and edit blockers of a declaration that has no visible use. */
    negativeEvidence: (query, resolved) => {
      const inputGaps = unresolved.inputGaps(query, resolved);
      return {
        inputGaps,
        editBlockers: [
          ...buildOutput.editBlockers(query),
          ...(inputGaps.length > 0 ? ["unresolved-types"] : []),
        ],
      };
    },
  };
};
