import { fallowFindings } from "../lib/fallow-report.mjs";

const CANDIDATE_RULE = "unused-class-member";

/** The unused class members of a corpus report, which selects only that rule. */
export const findCandidates = (output) =>
  fallowFindings(output, "dead-code").map(({ rule, details }) => {
    if (rule !== CANDIDATE_RULE) {
      throw new Error(`machine output has a ${rule} finding, expected only ${CANDIDATE_RULE}`);
    }
    return details;
  });

/** The type-aware metadata of a report. A refined run must have it. */
export const machineTypeAware = (projectId, output, refined) => {
  const metadata = output._meta?.type_aware ?? null;
  if (refined && metadata === null) {
    throw new Error(`${projectId} refined run has no _meta.type_aware section`);
  }
  return metadata;
};
