// The tracked corpus evidence names the analyzer version that produced it.
// The age of the evidence is not a gate: the `release-check` corpus command in
// release-validation.yml fails when the analyzer output no longer matches the
// reviewed evidence. This check keeps the policy file to its one key, so that
// no age limit or exception comes back unnoticed.

const SEMVER = /^(\d+)\.(\d+)\.(\d+)$/;
const POLICY_KEYS = ["schema_version"];

const POLICY_RULES = [
  [
    (policy) => JSON.stringify(Object.keys(policy).toSorted()) === JSON.stringify(POLICY_KEYS),
    "freshness policy accepts only schema_version",
  ],
  [(policy) => policy.schema_version === 1, "freshness policy schema_version must be 1"],
];

const policyErrors = (policy) =>
  POLICY_RULES.filter(([valid]) => !valid(Object(policy))).map(([, message]) => message);

/**
 * Check the freshness policy and the analyzer version that the tracked corpus
 * evidence names, and return one message per violation.
 */
export const evidenceFreshnessErrors = ({ evidenceVersion, policy }) => {
  const invalidPolicy = policyErrors(policy);
  if (invalidPolicy.length > 0) return invalidPolicy;
  const evidenceText = String(evidenceVersion ?? "").replace(/^fallow\s+/, "");
  if (!SEMVER.test(evidenceText.trim())) {
    return [`cannot read the evidence version "${evidenceVersion}"`];
  }
  return [];
};

/** Apply the freshness policy to the tracked evidence file. */
export const trackedEvidenceFreshnessErrors = ({ evidence, policy }) =>
  evidenceFreshnessErrors({
    evidenceVersion: evidence?.generated_from?.discovery_provenance?.fallow?.version,
    policy,
  });
