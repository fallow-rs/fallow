import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { test } from "node:test";
import * as esm from "@fallow-cli/instrument";

const require = createRequire(import.meta.url);

test("import and require give the same functions", () => {
  const cjs = require("@fallow-cli/instrument");
  assert.equal(esm.instrument, cjs.instrument);
  assert.equal(esm.applyCounters, cjs.applyCounters);
  assert.equal(esm.coreVersion, cjs.coreVersion);
  assert.equal(esm.default, cjs);
});
