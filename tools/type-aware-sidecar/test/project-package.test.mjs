import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";

import { projectPackage } from "../src/project-package.mjs";
import { MAX_CONFIG_DOCUMENT_BYTES } from "../src/regular-file.mjs";

test(
  "a package.json that links to a special file is not read",
  { skip: process.platform !== "linux" && "the test needs /dev/zero" },
  () => {
    const root = mkdtempSync(path.join(os.tmpdir(), "fallow-project-package-"));
    try {
      const project = { id: "p1", configFileName: path.join(root, "tsconfig.json") };
      const manifest = path.join(root, "package.json");
      symlinkSync("/dev/zero", manifest);
      assert.deepEqual(projectPackage(root, project), { root, json: {} });

      rmSync(manifest);
      writeFileSync(manifest, '{"name":"app"}');
      assert.deepEqual(projectPackage(root, project), { root, json: { name: "app" } });
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  },
);

test("a package.json outside the read scope or above the size limit is not read", () => {
  const base = mkdtempSync(path.join(os.tmpdir(), "fallow-project-package-"));
  try {
    const root = path.join(base, "root");
    const outside = path.join(base, "outside");
    mkdirSync(root);
    mkdirSync(outside);
    writeFileSync(path.join(outside, "package.json"), '{"name":"outside"}');
    // A junction needs no extra right on Windows.
    symlinkSync(outside, path.join(root, "linked"), "junction");
    const packageOf = (directory) =>
      projectPackage(root, { id: "p1", configFileName: path.join(directory, "tsconfig.json") });
    const linked = path.join(root, "linked");
    assert.deepEqual(packageOf(linked), { root: linked, json: {} });

    const text = JSON.stringify({ name: "app" });
    writeFileSync(path.join(root, "package.json"), text.padEnd(MAX_CONFIG_DOCUMENT_BYTES));
    assert.deepEqual(packageOf(root), { root, json: { name: "app" } });
    writeFileSync(path.join(root, "package.json"), text.padEnd(MAX_CONFIG_DOCUMENT_BYTES + 1));
    assert.deepEqual(packageOf(root), { root, json: {} });
  } finally {
    rmSync(base, { recursive: true, force: true });
  }
});
