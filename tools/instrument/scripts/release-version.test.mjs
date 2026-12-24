import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { join } from "node:path";
import { test } from "node:test";

import { PACKAGE_ROOT, readJson } from "./packages.mjs";
import { resolveRelease } from "./release-version.mjs";

const SCRIPT = join(PACKAGE_ROOT, "scripts", "release-version.mjs");

test("a release is the manifest version or a release candidate of it", () => {
  assert.deepEqual(resolveRelease("0.1.0", "0.1.0"), { version: "0.1.0", npmTag: "latest" });
  assert.deepEqual(resolveRelease("0.1.0-rc.0", "0.1.0"), {
    version: "0.1.0-rc.0",
    npmTag: "next",
  });
  assert.equal(resolveRelease("0.1.0-rc.12", "0.1.0").npmTag, "next");
  for (const input of [
    "",
    "v0.1.0",
    "0.1.1",
    "0.1.1-rc.0",
    "0.1.0-rc",
    "0.1.0-rc.01",
    "0.1.0-rc.1.2",
    "0.1.0-beta.1",
    "0.1.00-rc.1",
    "0.1.0-rc.1\nnpm_tag=latest",
  ]) {
    assert.throws(() => resolveRelease(input, "0.1.0"), /is not 0\.1\.0 or/u, input);
  }
  assert.throws(() => resolveRelease("0.1.0-rc.1", "0.1.0-rc.1"), /MAJOR\.MINOR\.PATCH/u);
});

test("the command prints the outputs of the workflow step", () => {
  const version = `${readJson(join(PACKAGE_ROOT, "package.json")).version}-rc.0`;
  const output = execFileSync(process.execPath, [SCRIPT, version], { encoding: "utf8" });
  assert.equal(output, `version=${version}\nnpm_tag=next\n`);
});
