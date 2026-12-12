import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

import { initTestFiles } from "../src/adapters/child-process.mjs";

// The scheduler gives each later companion the test files of the first
// companion (issue #6281). A test can delete a listed file during the run.
// The later companion must then start, as it did when it found its files
// with a glob, and not fail on the deleted file.

const PATTERNS = ["**/*.test.ts"];

test("a listed test file that no longer exists is left out", () => {
  const root = mkdtempSync(join(tmpdir(), "fallow-listed-"));
  try {
    mkdirSync(join(root, "test"));
    writeFileSync(join(root, "test/a.test.ts"), "");
    const init = { options: { test_files: ["test/gone.test.ts", "test/a.test.ts"] } };
    assert.deepEqual(initTestFiles(root, init, PATTERNS), ["test/a.test.ts"]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});
