import assert from "node:assert/strict";
import { test } from "node:test";
import { coreVersion, instrument } from "@fallow-cli/instrument";
import * as reference from "oxc-coverage-instrument";

import packageJson from "../package.json" with { type: "json" };
import { optionSets, sources } from "./sources.mjs";

test("the binary and the reference package have the same instrumenter version", () => {
  assert.equal(coreVersion(), packageJson.devDependencies["oxc-coverage-instrument"]);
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
