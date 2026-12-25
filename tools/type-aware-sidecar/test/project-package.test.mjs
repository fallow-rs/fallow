import assert from "node:assert/strict";
import { mkdtempSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";

import { projectPackage } from "../src/project-package.mjs";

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
