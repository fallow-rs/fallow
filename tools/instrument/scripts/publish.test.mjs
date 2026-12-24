import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { cpSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, before, test } from "node:test";

import { pack } from "./pack.mjs";
import { PACKAGES, PACKAGE_ROOT, PLATFORM_PACKAGES } from "./packages.mjs";
import { publish, publishedIntegrity } from "./publish.mjs";
import { VERSION, writeAddons } from "./test-support/addons.mjs";

const SCRIPT = join(PACKAGE_ROOT, "scripts", "publish.mjs");

let dir;
let out;
let tarballs;

before(() => {
  dir = mkdtempSync(join(tmpdir(), "instrument-publish-test-"));
  out = join(dir, "out");
  tarballs = pack({ version: VERSION, addons: writeAddons(join(dir, "addons")), out });
});
after(() => rmSync(dir, { recursive: true, force: true }));

/** An npm stand-in with the given versions on the registry. */
const fakeNpm = (registry = {}, failOn = null) => {
  const published = [];
  const npm = (args) => {
    if (args[0] === "view") {
      const integrity = registry[args[1]];
      return integrity
        ? { status: 0, stdout: `${JSON.stringify(integrity)}\n`, stderr: "" }
        : { status: 1, stdout: "", stderr: "npm error code E404\n" };
    }
    if (args[1].includes(`${failOn}-0.1.0`)) return { status: 1 };
    published.push(args);
    return { status: 0 };
  };
  return { npm, published };
};

const release = { version: VERSION, tag: "next", provenance: true, log: () => {} };

test("publish sends each package once, the root last", () => {
  const { npm, published } = fakeNpm();
  publish({ ...release, dir: out, npm });
  assert.deepEqual(
    published.map((args) => args[1]),
    tarballs.map(({ file }) => join(out, file)),
  );
  for (const args of published) {
    assert.deepEqual(args.slice(2), [
      "--access",
      "public",
      "--tag",
      "next",
      "--ignore-scripts",
      "--provenance",
    ]);
  }
});

test("a second run skips equal bytes and refuses other bytes", () => {
  const [first, second] = tarballs;
  const { npm, published } = fakeNpm({ [`${first.name}@${VERSION}`]: first.integrity });
  publish({ ...release, dir: out, npm });
  assert.equal(published.length, PACKAGES.length - 1);
  const other = fakeNpm({ [`${second.name}@${VERSION}`]: "sha512-other" });
  assert.throws(() => publish({ ...release, dir: out, npm: other.npm }), /other bytes/u);
});

test("a failed platform package stops the run before the root package", () => {
  const { npm, published } = fakeNpm({}, "instrument-linux-x64-gnu");
  assert.throws(() => publish({ ...release, dir: out, npm }), /did not publish/u);
  assert.ok(published.length < PLATFORM_PACKAGES.length);
});

test("publish refuses a wrong dist-tag, a wrong version and changed bytes", () => {
  const { npm, published } = fakeNpm();
  const attempt = (options) => () => publish({ ...release, dir: out, npm, ...options });
  assert.throws(attempt({ tag: "latest" }), /dist-tag/u);
  assert.throws(attempt({ version: "0.1.0" }), /dist-tag/u);
  assert.throws(attempt({ version: "0.1.0", tag: "latest" }), /has version 0\.1\.0-rc\.3/u);
  const changed = join(dir, "changed");
  cpSync(out, changed, { recursive: true });
  writeFileSync(join(changed, tarballs[0].file), "x");
  assert.throws(attempt({ dir: changed }), /does not match its integrity/u);
  assert.equal(published.length, 0);
});

test("a registry failure does not read as an unpublished version", () => {
  const npm = () => ({ status: 1, stdout: "", stderr: "npm error code E503\n" });
  assert.throws(() => publishedIntegrity("a@1.0.0", npm), /E503/u);
});

test("the command refuses a wrong dist-tag before it calls npm", () => {
  const { status, stderr } = spawnSync(
    process.execPath,
    [SCRIPT, "--tarballs", out, "--version", VERSION, "--tag", "latest"],
    { encoding: "utf8", env: { PATH: "" } },
  );
  assert.equal(status, 1);
  assert.match(stderr, /must not use the dist-tag latest/u);
});
