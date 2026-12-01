import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import {
  evidenceFreshnessErrors,
  trackedEvidenceFreshnessErrors,
} from "./type-aware-corpus/freshness.mjs";

const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const policy = () => ({ schema_version: 1 });

test("evidence of any age passes, because release-check catches drift", () => {
  for (const evidenceVersion of ["fallow 3.9.1", "fallow 2.0.0", "fallow 3.52.0"]) {
    assert.deepEqual(evidenceFreshnessErrors({ evidenceVersion, policy: policy() }), []);
  }
});

test("the policy accepts no lag, waiver or other extra key", () => {
  for (const extra of [
    { maximum_minor_lag: 6 },
    { waiver: { issue: "https://github.com/fallow-rs/fallow/issues/1", until_version: "9.0.0" } },
    { waiver: null },
    { note: "x" },
  ]) {
    const errors = evidenceFreshnessErrors({
      evidenceVersion: "fallow 3.9.1",
      policy: { ...policy(), ...extra },
    });
    assert.equal(errors.length, 1);
    assert.match(errors[0], /freshness policy accepts only schema_version/);
  }
});

test("a malformed policy or evidence version fails", () => {
  assert.match(
    evidenceFreshnessErrors({ evidenceVersion: "fallow 3.9.1", policy: { schema_version: 2 } })[0],
    /schema_version must be 1/,
  );
  for (const evidenceVersion of ["fallow", undefined, "fallow 3.9"]) {
    assert.match(
      evidenceFreshnessErrors({ evidenceVersion, policy: policy() })[0],
      /cannot read the evidence version/,
    );
  }
});

test("tracked type-aware corpus evidence names its analyzer version", () => {
  const errors = trackedEvidenceFreshnessErrors({
    evidence: JSON.parse(
      readFileSync(resolve(REPO_ROOT, "benchmarks/type-aware-corpus-evidence.json"), "utf8"),
    ),
    policy: JSON.parse(
      readFileSync(resolve(REPO_ROOT, "benchmarks/type-aware-corpus-freshness.json"), "utf8"),
    ),
  });
  assert.deepEqual(errors, []);
});
