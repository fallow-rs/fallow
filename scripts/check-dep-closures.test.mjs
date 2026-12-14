import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { checkClosures, packageNames } from "./check-dep-closures.mjs";

const treeWith = (trees) => (crate) => `${crate} v1.0.0 (/repo/crates/root)\n${trees[crate] ?? ""}`;

test("normal trees allow the root itself and packages with similar names", () => {
  const tree = treeWith({
    "fallow-process": "serde_core v1.0.0\nsha2-asm v0.1.0\n",
    "fallow-core": "fallow-config v1.0.0 (/repo/crates/config)\nrustls-pki-types v1.0.0\n",
    "fallow-engine": "ureq v3.0.0\n",
  });
  assert.deepEqual(checkClosures(tree), []);
});

test("report transitive dependencies once per root and enforce leaf independence", () => {
  const tree = treeWith({
    "fallow-types": "helper v1.0.0\nwindows-sys v0.61.0\nwindows-sys v0.61.0 (*)\n",
    "fallow-process": "fallow-io v1.0.0 (/repo/crates/io)\nserde v1.0.0\n",
    "fallow-engine": "schemars v1.0.0\n",
  });
  assert.deepEqual(checkClosures(tree), [
    "fallow-types depends on windows-sys",
    "fallow-process depends on fallow-io",
    "fallow-process depends on serde",
    "fallow-engine depends on schemars",
  ]);
});

test("a successful dev-only inverse query supplies no package evidence", () => {
  const inverse = { status: 0, stdout: "", stderr: "warning: nothing to print.\n" };
  assert.deepEqual(packageNames(inverse.stdout), []);
  assert.throws(() => checkClosures(() => inverse.stdout), /Missing root package/u);
});

test("the command fails when Cargo succeeds but reports a forbidden dependency", (t) => {
  const dir = mkdtempSync(join(tmpdir(), "fallow-dep-closures-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  writeFileSync(
    join(dir, "cargo"),
    `#!/bin/sh
while [ "$#" -gt 0 ] && [ "$1" != -p ]; do shift; done
echo "$2 v1.0.0"
if [ "$2" = fallow-output ]; then
  echo "ureq v3.0.0"
fi
`,
    { mode: 0o755 },
  );
  const result = spawnSync(process.execPath, ["scripts/check-dep-closures.mjs"], {
    cwd: new URL("../", import.meta.url),
    env: { PATH: dir },
    encoding: "utf8",
  });
  assert.equal(result.status, 1, result.stderr);
  assert.match(result.stderr, /fallow-output depends on ureq/u);
});
