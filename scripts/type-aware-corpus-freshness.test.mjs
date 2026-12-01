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
const policy = () => ({ schema_version: 1, maximum_minor_lag: 6 });

test("fresh evidence within the minor lag passes", () => {
  assert.deepEqual(
    evidenceFreshnessErrors({
      evidenceVersion: "fallow 3.30.2",
      workspaceVersion: "3.36.0",
      policy: policy(),
    }),
    [],
  );
});

test("evidence older than the minor lag fails and names the remedy", () => {
  const errors = evidenceFreshnessErrors({
    evidenceVersion: "fallow 3.9.1",
    workspaceVersion: "3.35.0",
    policy: policy(),
  });
  assert.equal(errors.length, 1);
  assert.match(errors[0], /fallow 3\.9\.1 is 26 minor releases behind 3\.35\.0/);
  assert.match(errors[0], /npm run type-aware:corpus/);
});

test("a different major version is always stale", () => {
  const errors = evidenceFreshnessErrors({
    evidenceVersion: "fallow 3.40.0",
    workspaceVersion: "4.0.0",
    policy: policy(),
  });
  assert.equal(errors.length, 1);
  assert.match(errors[0], /major/);
});

test("the policy accepts no waiver or other extra key", () => {
  for (const extra of [
    { waiver: { issue: "https://github.com/fallow-rs/fallow/issues/1", until_version: "9.0.0" } },
    { waiver: null },
    { note: "x" },
  ]) {
    const errors = evidenceFreshnessErrors({
      evidenceVersion: "fallow 3.9.1",
      workspaceVersion: "3.35.0",
      policy: { ...policy(), ...extra },
    });
    assert.equal(errors.length, 1);
    assert.match(errors[0], /freshness policy accepts only schema_version and maximum_minor_lag/);
  }
});

test("a malformed policy or version fails", () => {
  assert.match(
    evidenceFreshnessErrors({
      evidenceVersion: "fallow 3.9.1",
      workspaceVersion: "3.35.0",
      policy: { schema_version: 1, maximum_minor_lag: -1 },
    })[0],
    /maximum_minor_lag/,
  );
  assert.match(
    evidenceFreshnessErrors({
      evidenceVersion: "fallow",
      workspaceVersion: "3.35.0",
      policy: policy(),
    })[0],
    /evidence version/,
  );
});

test("the workspace version reader accepts header comments and indentation", () => {
  const evidence = {
    generated_from: { discovery_provenance: { fallow: { version: "fallow 3.35.0" } } },
  };
  const cargoToml =
    '[package]\nversion = "0.1.0"\n\n[workspace.package] # shared\n  version = "3.36.0"\r\n';
  assert.deepEqual(trackedEvidenceFreshnessErrors({ evidence, cargoToml, policy: policy() }), []);
});

test("tracked type-aware corpus evidence is fresh", () => {
  const errors = trackedEvidenceFreshnessErrors({
    evidence: JSON.parse(
      readFileSync(resolve(REPO_ROOT, "benchmarks/type-aware-corpus-evidence.json"), "utf8"),
    ),
    cargoToml: readFileSync(resolve(REPO_ROOT, "Cargo.toml"), "utf8"),
    policy: JSON.parse(
      readFileSync(resolve(REPO_ROOT, "benchmarks/type-aware-corpus-freshness.json"), "utf8"),
    ),
  });
  assert.deepEqual(errors, []);
});
