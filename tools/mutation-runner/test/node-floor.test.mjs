import assert from "node:assert/strict";
import test from "node:test";

import { isSupportedVersion, unsupportedVersion } from "../src/adapters/common.mjs";

// Node 22.18 to 22.22 run a CommonJS file that a `load` hook of
// `module.registerHooks` serves in the CommonJS wrapper of the ESM loader,
// when the process also has async loader hooks. Its `require` has no
// `require.cache`, does not load JSON, and skips the compile step of a loader
// such as tsx. So a test child under the overlay hook fails on those versions.
// Node 22.23 has the fix (nodejs/node#57327), so the node-test runner starts
// there (#5909).
for (const version of ["22.18.0", "22.20.0", "22.22.9", "27.0.0"]) {
  test(`the node-test runner refuses Node.js ${version}`, () => {
    assert.equal(isSupportedVersion("node-test", version), false);
  });
}

for (const version of ["22.23.0", "24.0.0", "26.13.0"]) {
  test(`the node-test runner accepts Node.js ${version}`, () => {
    assert.equal(isSupportedVersion("node-test", version), true);
  });
}

test("the refusal names the supported range with the 22.23.0 floor", () => {
  const error = unsupportedVersion("node-test", "node:test of Node.js 22.22.0");
  assert.equal(error.code, "runner-version");
  assert.equal(
    error.message,
    "node:test of Node.js 22.22.0 is not supported; the supported range is >=22.23.0 <27.0.0",
  );
});
