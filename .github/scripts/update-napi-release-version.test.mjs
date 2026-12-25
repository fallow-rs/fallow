import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

import { updateNapiIndexJs, updateNapiPackageJson } from "./update-napi-release-version.mjs";

const SCRIPT = fileURLToPath(new URL("./update-napi-release-version.mjs", import.meta.url));
const REPO_INDEX_JS = fileURLToPath(new URL("../../crates/napi/index.js", import.meta.url));

const sampleIndex = `
if (bindingPackageVersion !== '4.0.0' && process.env.NAPI_RS_ENFORCE_VERSION_CHECK) {
  throw new Error(\`Native binding package version mismatch, expected 4.0.0 but got \${bindingPackageVersion}. You can reinstall dependencies to fix this issue.\`)
}
if (bindingPackageVersion !== '4.0.0' && process.env.NAPI_RS_ENFORCE_VERSION_CHECK) {
  throw new Error(\`Native binding package version mismatch, expected 4.0.0 but got \${bindingPackageVersion}. You can reinstall dependencies to fix this issue.\`)
}
`;

test("updates package.json version and managed optionalDependencies only", () => {
  const input = JSON.stringify({
    name: "@fallow-cli/fallow-node",
    version: "4.0.0",
    optionalDependencies: {
      "@fallow-cli/fallow-node-linux-x64-gnu": "4.0.0",
      "fallow-type-aware": "4.0.0",
      "fallow-similar-code": "4.0.0",
      "unrelated-dep": "1.2.3",
    },
  });
  const out = JSON.parse(updateNapiPackageJson(input, "4.0.2-rc.1"));
  assert.equal(out.version, "4.0.2-rc.1");
  assert.equal(out.optionalDependencies["@fallow-cli/fallow-node-linux-x64-gnu"], "4.0.2-rc.1");
  assert.equal(out.optionalDependencies["fallow-type-aware"], "4.0.2-rc.1");
  assert.equal(out.optionalDependencies["fallow-similar-code"], "4.0.2-rc.1");
  assert.equal(out.optionalDependencies["unrelated-dep"], "1.2.3");
});

test("rewrites all embedded checks in index.js including prerelease versions", () => {
  const { updated, count } = updateNapiIndexJs(sampleIndex, "4.0.2-rc.1");
  assert.equal(count, 2);
  assert.doesNotMatch(updated, /4\.0\.0/u);
  assert.equal(updated.match(/bindingPackageVersion !== '4\.0\.2-rc\.1'/gu)?.length, 2);
  assert.equal(
    updated.match(/expected 4\.0\.2-rc\.1 but got \$\{bindingPackageVersion\}/gu)?.length,
    2,
  );
});

test("handles the real repository crates/napi/index.js", () => {
  const realIndex = readFileSync(REPO_INDEX_JS, "utf8");
  const { updated, count } = updateNapiIndexJs(realIndex, "9.9.9");
  assert.ok(count >= 20, `expected at least 20 checks, got ${count}`);
  assert.equal(updated.match(/bindingPackageVersion !== '9\.9\.9'/gu)?.length, count);
  assert.equal(
    updated.match(/expected 9\.9\.9 but got \$\{bindingPackageVersion\}/gu)?.length,
    count,
  );
});

test("fails when index.js has no embedded version checks or mismatched counts", () => {
  assert.throws(() => updateNapiIndexJs("module.exports = {};", "4.0.2"), /Expected embedded/u);
  assert.throws(
    () =>
      updateNapiIndexJs(
        "if (bindingPackageVersion !== '4.0.0') { throw new Error('other'); }",
        "4.0.2",
      ),
    /Expected embedded|Mismatched/u,
  );
});

test("CLI updates both files and rejects invalid versions", () => {
  const dir = mkdtempSync(join(tmpdir(), "napi-ver-"));
  try {
    const pkgPath = join(dir, "package.json");
    const indexPath = join(dir, "index.js");
    writeFileSync(
      pkgPath,
      JSON.stringify({
        version: "4.0.0",
        optionalDependencies: { "@fallow-cli/fallow-node-darwin-arm64": "4.0.0" },
      }),
    );
    writeFileSync(indexPath, sampleIndex);

    const bad = spawnSync(process.execPath, [SCRIPT, "--version", "not-a-semver"], {
      encoding: "utf8",
    });
    assert.equal(bad.status, 2);

    const ok = spawnSync(
      process.execPath,
      [SCRIPT, "--version", "4.0.2", "--package-json", pkgPath, "--index-js", indexPath],
      { encoding: "utf8" },
    );
    assert.equal(ok.status, 0, ok.stderr);
    assert.equal(JSON.parse(readFileSync(pkgPath, "utf8")).version, "4.0.2");
    assert.doesNotMatch(readFileSync(indexPath, "utf8"), /4\.0\.0/u);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
