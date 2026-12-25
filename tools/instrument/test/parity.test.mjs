import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { coreVersion, instrument } from "@fallow-cli/instrument";
import * as reference from "oxc-coverage-instrument";

import { optionSets, sources } from "./sources.mjs";

test("the binary and the reference package have the same instrumenter version", () => {
  // The reference package does not export its package.json.
  const entry = createRequire(import.meta.url).resolve("oxc-coverage-instrument");
  const { version } = JSON.parse(readFileSync(join(dirname(entry), "package.json"), "utf8"));
  assert.equal(coreVersion(), version);
});

for (const [setName, optionsFor] of Object.entries(optionSets)) {
  test(`the result equals that of oxc-coverage-instrument: ${setName}`, () => {
    for (const source of sources) {
      const args = [source.text, source.name, optionsFor(source)];
      const expected = reference.instrument(...args);
      const actual = instrument(...args);
      assert.equal(actual.code, expected.code, source.name);
      assert.equal(actual.coverageMap, expected.coverageMap, source.name);
      assert.equal(actual.sourceMap, expected.sourceMap, source.name);
      assert.deepEqual(actual, expected, source.name);
    }
  });
}
