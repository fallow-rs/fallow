import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { checkClosures, packageNames } from "./check-dep-closures.mjs";

const treeWith =
  (trees, minimal = {}, direct = {}) =>
  (crate, flags) =>
    `${crate} v1.0.0 (/repo/crates/root)\n${(flags.includes("--depth") ? direct : flags.length ? minimal : trees)[crate] ?? ""}`;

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

test("default consumers exclude schema derives and minimal roots exclude transports", () => {
  const tree = treeWith(
    {
      "fallow-type-aware": "schemars v1.0.0",
      "fallow-similar": "ureq v3.0.0",
      "fallow-cli": "ureq v3.0.0\nschemars_derive v1.0.0",
      "fallow-lsp": "schemars_derive v1.0.0",
      "fallow-node": "schemars v1.0.0",
    },
    {
      "fallow-engine": "rustls v0.23.0",
      "fallow-cli":
        "open v5.0.0\nfallow-license v1.0.0\ntokio v1.0.0\noxc_coverage_instrument v0.21.0",
    },
  );
  assert.deepEqual(checkClosures(tree), [
    "fallow-type-aware depends on schemars",
    "fallow-similar depends on ureq",
    "fallow-cli depends on schemars_derive",
    "fallow-lsp depends on schemars_derive",
    "fallow-node depends on schemars",
    "fallow-engine --no-default-features depends on rustls",
    "fallow-cli --no-default-features depends on open",
    "fallow-cli --no-default-features depends on fallow-license",
    "fallow-cli --no-default-features depends on tokio",
    "fallow-cli --no-default-features depends on oxc_coverage_instrument",
  ]);
});

test("the minimal CLI allows Ed25519 for Wire v1 and excludes ring and ML-DSA", () => {
  const tree = treeWith(
    { "fallow-process": "ed25519-dalek v3.0.0" },
    { "fallow-cli": "ed25519-dalek v3.0.0\nring v0.17.14\nml-dsa v0.1.0" },
  );
  assert.deepEqual(checkClosures(tree), [
    "fallow-process depends on ed25519-dalek",
    "fallow-cli --no-default-features depends on ring",
    "fallow-cli --no-default-features depends on ml-dsa",
  ]);
});

test("minimal CLI builds exclude mutation and the AST mutator stays independent", () => {
  const tree = treeWith(
    { "fallow-mutation": "fallow-config v1.0.0" },
    { "fallow-cli": "fallow-mutation v1.0.0\nfallow-mutation-runner v1.0.0" },
  );
  assert.deepEqual(checkClosures(tree), [
    "fallow-mutation depends on fallow-config",
    "fallow-cli --no-default-features depends on fallow-mutation",
    "fallow-cli --no-default-features depends on fallow-mutation-runner",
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
args=" $* "
while [ "$#" -gt 0 ] && [ "$1" != -p ]; do shift; done
echo "$2 v1.0.0"
if [ "$2" = fallow-output ]; then
  echo "ureq v3.0.0"
fi
case "$args" in
  *" --no-default-features "*) echo "httpdate v1.0.0" ;;
esac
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
  assert.match(result.stderr, /fallow-cli --no-default-features depends on httpdate/u);
  assert.doesNotMatch(result.stderr, /fallow-cli depends on httpdate/u);
});
