// The tracked corpus evidence names the analyzer version that produced it.
// This check ties that version to the workspace version: a release bump past
// the allowed lag fails CI until the full gate runs again. The policy has no
// exception. Between regenerations, the `release-check` corpus command in
// release-validation.yml checks that the evidence still matches the reviews.

const SEMVER = /^(\d+)\.(\d+)\.(\d+)$/;
const POLICY_KEYS = ["maximum_minor_lag", "schema_version"];
const REGENERATE =
  "Run the full `npm run type-aware:corpus` gate and commit the regenerated evidence";

const parseVersion = (text) => {
  const match = SEMVER.exec(String(text ?? "").trim());
  return match ? match.slice(1, 4).map(Number) : null;
};

const POLICY_RULES = [
  [
    (policy) => JSON.stringify(Object.keys(policy).toSorted()) === JSON.stringify(POLICY_KEYS),
    "freshness policy accepts only schema_version and maximum_minor_lag",
  ],
  [(policy) => policy.schema_version === 1, "freshness policy schema_version must be 1"],
  [
    (policy) => Number.isInteger(policy.maximum_minor_lag) && policy.maximum_minor_lag >= 0,
    "freshness policy maximum_minor_lag must be a non-negative integer",
  ],
];

const policyErrors = (policy) =>
  POLICY_RULES.filter(([valid]) => !valid(Object(policy))).map(([, message]) => message);

const staleness = (evidence, workspace, maximumMinorLag) => {
  if (evidence[0] !== workspace[0]) return "is from another major version than";
  const lag = workspace[1] - evidence[1];
  return lag > maximumMinorLag ? `is ${lag} minor releases behind` : null;
};

/**
 * Compare the analyzer version that produced the tracked corpus evidence with
 * the workspace version, and return one message per policy violation.
 */
export const evidenceFreshnessErrors = ({ evidenceVersion, workspaceVersion, policy }) => {
  const invalidPolicy = policyErrors(policy);
  if (invalidPolicy.length > 0) return invalidPolicy;
  const evidenceText = String(evidenceVersion ?? "").replace(/^fallow\s+/, "");
  const evidence = parseVersion(evidenceText);
  const workspace = parseVersion(workspaceVersion);
  if (evidence === null) return [`cannot read the evidence version "${evidenceVersion}"`];
  if (workspace === null) return [`cannot read the workspace version "${workspaceVersion}"`];
  const stale = staleness(evidence, workspace, policy.maximum_minor_lag);
  if (stale === null) return [];
  return [
    `type-aware corpus evidence from fallow ${evidenceText} ${stale} ${workspaceVersion} (maximum lag ${policy.maximum_minor_lag}). ${REGENERATE}.`,
  ];
};

const workspacePackageVersion = (cargoToml) => {
  const section = /^\[workspace\.package\]\s*(?:#.*)?$([\s\S]*?)(?=^\[|(?![\s\S]))/m.exec(
    cargoToml,
  );
  return /^\s*version\s*=\s*"([^"]+)"/m.exec(section?.[1] ?? "")?.[1];
};

/** Apply the freshness policy to the tracked evidence file and the root Cargo manifest. */
export const trackedEvidenceFreshnessErrors = ({ evidence, cargoToml, policy }) =>
  evidenceFreshnessErrors({
    evidenceVersion: evidence?.generated_from?.discovery_provenance?.fallow?.version,
    workspaceVersion: workspacePackageVersion(cargoToml),
    policy,
  });
