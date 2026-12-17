// Imports the package by its published name, as the README shows. Node
// resolves the name through the `exports` map of package.json, so this test
// covers the entry points that users load.
import { strict as assert } from "node:assert";
import { createRequire } from "node:module";

import fallow, * as namespace from "@fallow-cli/fallow-node";
import { analyze, audit, similarCode } from "@fallow-cli/fallow-node";

const require = createRequire(import.meta.url);
const required = require("@fallow-cli/fallow-node");

assert.equal(typeof analyze, "function");
assert.equal(typeof audit, "function");
assert.equal(fallow, required, "the default ESM export is the CommonJS export");
assert.equal(
  similarCode,
  required.similarCode,
  "the named export is the wrapped similarCode of the loader",
);

const bindingFunctions = Object.keys(required).filter(
  (name) => typeof required[name] === "function",
);
assert.deepEqual(bindingFunctions.toSorted(), [
  "analyze",
  "audit",
  "guard",
  "impactClosure",
  "inspect",
  "project",
  "security",
  "similarCode",
]);
assert.deepEqual(Object.getOwnPropertyNames(required).toSorted(), bindingFunctions.toSorted());
for (const name of [
  "detectDeadCode",
  "detectArchitecture",
  "detectDuplication",
  "detectFeatureFlags",
  "detectSimilarCode",
  "detectBoundaryViolations",
  "detectCircularDependencies",
  "computeHealth",
  "computeComplexity",
]) {
  assert.throws(() => required[name], {
    name: "FallowRemovedExportError",
    message: /analyze|similarCode/,
  });
  assert.equal(name in namespace, false);
}
const namedExports = new Map(Object.entries(namespace));
for (const name of bindingFunctions) {
  assert.equal(namedExports.get(name), required[name], `named ESM export ${name}`);
}

const invalid = analyze({ kind: "duplication", root: process.cwd(), minOccurrences: 1 });
assert.ok(invalid instanceof Promise, "an invalid option returns a promise, not a throw");
await assert.rejects(invalid, /min_occurrences must be at least 2/);

const report = await analyze({ root: process.cwd(), noCache: true });
assert.equal(typeof report, "object");
console.log("  [PASS] named ESM imports of the package name");
