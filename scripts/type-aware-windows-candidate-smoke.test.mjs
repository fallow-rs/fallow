import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

import {
  assertCommandSucceeded,
  assertSemanticReport,
  assertSmokePreconditions,
  assertStatusReport,
  packedFilename,
  stageReleaseVersion,
  typeAwareMetadata,
} from "./type-aware-windows-candidate-smoke.mjs";

const BACKEND = "7.0.0";
const SCRIPT_PATH = fileURLToPath(
  new URL("./type-aware-windows-candidate-smoke.mjs", import.meta.url),
);

const semanticMetadata = (extra = {}) => ({
  executed: true,
  backend_version: BACKEND,
  candidate_count: 3,
  projects: ["tsconfig.json"],
  ...extra,
});

test("assertSmokePreconditions accepts a complete win32 setup", () => {
  assert.doesNotThrow(() =>
    assertSmokePreconditions({
      platform: "win32",
      candidateBinary: "fallow.exe",
      platformPackage: "@fallow-cli/win32-x64-msvc",
    }),
  );
});

test("assertSmokePreconditions rejects a host that is not win32", () => {
  assert.throws(
    () =>
      assertSmokePreconditions({
        platform: "linux",
        candidateBinary: "fallow",
        platformPackage: "@fallow-cli/linux-x64-gnu",
      }),
    { message: "Windows candidate smoke requires win32" },
  );
});

test("assertSmokePreconditions requires the candidate binary", () => {
  for (const candidateBinary of [undefined, ""]) {
    assert.throws(
      () =>
        assertSmokePreconditions({
          platform: "win32",
          candidateBinary,
          platformPackage: "@fallow-cli/win32-x64-msvc",
        }),
      { message: "FALLOW_CANDIDATE_BIN is required" },
    );
  }
});

test("assertSmokePreconditions requires a known platform package", () => {
  assert.throws(
    () =>
      assertSmokePreconditions({
        platform: "win32",
        candidateBinary: "fallow.exe",
        platformPackage: null,
      }),
    assert.AssertionError,
  );
});

test("assertCommandSucceeded returns stdout for an accepted status", () => {
  assert.equal(assertCommandSucceeded("git", ["status"], { status: 0, stdout: "clean" }), "clean");
  assert.equal(
    assertCommandSucceeded("fallow", ["dead-code"], { status: 1, stdout: "{}" }, [0, 1]),
    "{}",
  );
});

test("assertCommandSucceeded reports the command and its output on failure", () => {
  assert.throws(
    () =>
      assertCommandSucceeded("npm", ["pack", "--json"], {
        status: 2,
        stdout: "out",
        stderr: "err",
      }),
    { message: "npm pack --json failed\nout\nerr" },
  );
});

test("assertCommandSucceeded treats a timeout status of null as a failure", () => {
  assert.throws(() => assertCommandSucceeded("git", ["clone"], { status: null }), {
    message: "git clone failed\n\n",
  });
});

test("packedFilename reads the first tarball of npm 11 array output", () => {
  const stdout = JSON.stringify([{ filename: "fallow-2.0.0.tgz" }, { filename: "other.tgz" }]);
  assert.equal(packedFilename(stdout), "fallow-2.0.0.tgz");
});

test("packedFilename reads unscoped and scoped tarballs from npm 12 map output", () => {
  const unscoped = JSON.stringify({
    fallow: {
      id: "fallow@4.0.0",
      name: "fallow",
      filename: "fallow-4.0.0.tgz",
    },
  });
  const scoped = JSON.stringify({
    "@fallow-cli/win32-x64-msvc": {
      id: "@fallow-cli/win32-x64-msvc@4.0.0",
      name: "@fallow-cli/win32-x64-msvc",
      filename: "fallow-cli-win32-x64-msvc-4.0.0.tgz",
    },
  });
  assert.equal(packedFilename(unscoped), "fallow-4.0.0.tgz");
  assert.equal(packedFilename(scoped), "fallow-cli-win32-x64-msvc-4.0.0.tgz");
});

test("packedFilename rejects output that is not JSON", () => {
  assert.throws(() => packedFilename("npm warn"), SyntaxError);
});

test("packedFilename rejects malformed npm pack JSON shapes", () => {
  const cases = [
    ["null", "npm pack --json returned an unexpected JSON value"],
    ['"fallow-4.0.0.tgz"', "npm pack --json returned an unexpected JSON value"],
    ["42", "npm pack --json returned an unexpected JSON value"],
    ["[]", "npm pack --json did not return a valid tarball filename"],
    ["[null]", "npm pack --json did not return a valid tarball filename"],
    ["[{}]", "npm pack --json did not return a valid tarball filename"],
    [JSON.stringify([{ filename: "" }]), "npm pack --json did not return a valid tarball filename"],
    [
      JSON.stringify([{ filename: "   " }]),
      "npm pack --json did not return a valid tarball filename",
    ],
    [
      JSON.stringify([{ filename: " fallow-4.0.0.tgz " }]),
      "npm pack --json did not return a valid tarball filename",
    ],
    [
      JSON.stringify([{ filename: 123 }]),
      "npm pack --json did not return a valid tarball filename",
    ],
    [
      JSON.stringify([{ filename: "../fallow-4.0.0.tgz" }]),
      "npm pack --json did not return a valid tarball filename",
    ],
    [
      JSON.stringify([{ filename: "dir\\fallow-4.0.0.tgz" }]),
      "npm pack --json did not return a valid tarball filename",
    ],
    [
      JSON.stringify([{ filename: "x\u0000.tgz" }]),
      "npm pack --json did not return a valid tarball filename",
    ],
    [
      JSON.stringify([{ filename: "C:x.tgz" }]),
      "npm pack --json did not return a valid tarball filename",
    ],
    [
      JSON.stringify([{ filename: "a?.tgz" }]),
      "npm pack --json did not return a valid tarball filename",
    ],
    [
      JSON.stringify([{ filename: "package.json" }]),
      "npm pack --json did not return a valid tarball filename",
    ],
    [
      JSON.stringify([{ filename: ".tgz" }]),
      "npm pack --json did not return a valid tarball filename",
    ],
    ["{}", "npm pack --json package map must contain one entry"],
    [
      JSON.stringify({
        fallow: { filename: "fallow-4.0.0.tgz" },
        other: { filename: "other-1.0.0.tgz" },
      }),
      "npm pack --json package map must contain one entry",
    ],
    [
      JSON.stringify({ "": { filename: "fallow-4.0.0.tgz" } }),
      "npm pack --json package map key must be a trimmed non-empty package name",
    ],
    [
      JSON.stringify({ " fallow ": { filename: "fallow-4.0.0.tgz" } }),
      "npm pack --json package map key must be a trimmed non-empty package name",
    ],
    [
      JSON.stringify({ filename: "fallow-4.0.0.tgz" }),
      "npm pack --json did not return a valid tarball filename",
    ],
    [JSON.stringify({ fallow: null }), "npm pack --json did not return a valid tarball filename"],
    [JSON.stringify({ fallow: [] }), "npm pack --json did not return a valid tarball filename"],
    [JSON.stringify({ fallow: {} }), "npm pack --json did not return a valid tarball filename"],
    [
      JSON.stringify({ fallow: { filename: "" } }),
      "npm pack --json did not return a valid tarball filename",
    ],
    [
      JSON.stringify({ fallow: { filename: "x\u0000.tgz" } }),
      "npm pack --json did not return a valid tarball filename",
    ],
    [
      JSON.stringify({ fallow: { filename: "C:x.tgz" } }),
      "npm pack --json did not return a valid tarball filename",
    ],
    [
      JSON.stringify({ fallow: { filename: "package.json" } }),
      "npm pack --json did not return a valid tarball filename",
    ],
    [
      JSON.stringify({ fallow: { name: "other", filename: "fallow-4.0.0.tgz" } }),
      "npm pack --json package name does not match its map key",
    ],
  ];
  for (const [malformed, message] of cases) {
    assert.throws(() => packedFilename(malformed), { name: "Error", message }, malformed);
  }
});

test("stageReleaseVersion sets the version and keeps the key order", () => {
  const manifest = { name: "@fallow-cli/win32-x64-msvc", version: "1.0.0", os: ["win32"] };
  const staged = stageReleaseVersion(manifest, "2.0.0");
  assert.equal(
    JSON.stringify(staged),
    '{"name":"@fallow-cli/win32-x64-msvc","version":"2.0.0","os":["win32"]}',
  );
  assert.equal(manifest.version, "1.0.0");
});

test("assertStatusReport accepts the npm-wrapper backend", () => {
  assert.doesNotThrow(() =>
    assertStatusReport(
      { available: true, discovery_source: "npm-wrapper", backend_version: BACKEND },
      BACKEND,
    ),
  );
});

test("assertStatusReport rejects an unavailable, foreign, or stale backend", () => {
  const valid = { available: true, discovery_source: "npm-wrapper", backend_version: BACKEND };
  for (const status of [
    { ...valid, available: false },
    { ...valid, discovery_source: "path" },
    { ...valid, backend_version: "6.0.0" },
  ]) {
    assert.throws(() => assertStatusReport(status, BACKEND), assert.AssertionError);
  }
});

test("typeAwareMetadata reads the standalone and the combined report shape", () => {
  const metadata = semanticMetadata();
  assert.equal(typeAwareMetadata({ _meta: { type_aware: metadata } }), metadata);
  assert.equal(typeAwareMetadata({ _meta: { check: { type_aware: metadata } } }), metadata);
  assert.equal(typeAwareMetadata({}), undefined);
});

test("assertSemanticReport accepts a completed semantic pass", () => {
  assert.doesNotThrow(() =>
    assertSemanticReport({ _meta: { type_aware: semanticMetadata() } }, BACKEND),
  );
});

test("assertSemanticReport rejects a report without a completed semantic pass", () => {
  for (const result of [
    {},
    { _meta: { type_aware: semanticMetadata({ executed: false }) } },
    { _meta: { type_aware: semanticMetadata({ backend_version: "6.0.0" }) } },
    { _meta: { type_aware: semanticMetadata({ candidate_count: 0 }) } },
    { _meta: { check: { type_aware: semanticMetadata({ projects: [] }) } } },
  ]) {
    assert.throws(() => assertSemanticReport(result, BACKEND), assert.AssertionError);
  }
});

// The main guard must start the smoke when Node runs the script. If the guard
// fails to match, the CI step does nothing and still passes.
test(
  "running the script outside win32 starts the smoke and stops at the platform check",
  { skip: process.platform === "win32" },
  () => {
    const result = spawnSync(process.execPath, [SCRIPT_PATH], { encoding: "utf8" });
    assert.equal(result.status, 1);
    assert.match(result.stderr, /Windows candidate smoke requires win32/u);
  },
);
