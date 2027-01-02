import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { cpSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, before, test } from "node:test";

import { pack } from "./pack.mjs";
import {
  PACKAGES,
  PACKAGE_ROOT,
  PLATFORM_PACKAGES,
  ROOT_PACKAGE,
  TARBALL_MANIFEST,
  readJson,
} from "./packages.mjs";
import { compareVersions, npmField, publish } from "./publish.mjs";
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

/** An npm stand-in. The registry maps a package to its dist-tags, a version to its integrity. */
const fakeNpm = (registry = {}, failOn = null) => {
  const published = [];
  const npm = (args) => {
    if (args[0] === "view") {
      const value = registry[args[1]];
      return value
        ? { status: 0, stdout: `${JSON.stringify(value)}\n`, stderr: "" }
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

test("publish refuses a tarball whose own manifest has another version", () => {
  const relabeled = join(dir, "relabeled");
  cpSync(out, relabeled, { recursive: true });
  const list = tarballs.map((tarball) => ({ ...tarball, version: "0.1.0" }));
  writeFileSync(join(relabeled, TARBALL_MANIFEST), JSON.stringify(list));
  const { npm, published } = fakeNpm();
  assert.throws(
    () => publish({ ...release, dir: relabeled, version: "0.1.0", tag: "latest", npm }),
    /contains @fallow-cli\/instrument-darwin-arm64@0\.1\.0-rc\.3/u,
  );
  assert.equal(published.length, 0);
});

/** A copy of the release whose root tarball holds the changed manifest. */
const withRootManifest = (label, change) => {
  const copy = join(dir, label);
  const unpacked = join(dir, `${label}-root`);
  cpSync(out, copy, { recursive: true });
  mkdirSync(unpacked);
  const root = tarballs.at(-1);
  const path = join(copy, root.file);
  execFileSync("tar", ["-xzf", path, "-C", unpacked]);
  const manifestPath = join(unpacked, "package", "package.json");
  writeFileSync(manifestPath, JSON.stringify(change(readJson(manifestPath))));
  execFileSync("tar", ["-czf", path, "-C", unpacked, "package"]);
  const integrity = `sha512-${createHash("sha512").update(readFileSync(path)).digest("base64")}`;
  const list = [...tarballs.slice(0, -1), { ...root, integrity }];
  writeFileSync(join(copy, TARBALL_MANIFEST), JSON.stringify(list));
  return copy;
};

test("publish refuses a root package that is private, has a script or has a loose pin", () => {
  const cases = [
    ["private", (manifest) => ({ ...manifest, private: true }), /is private/u],
    ["scripts", (manifest) => ({ ...manifest, scripts: { install: "x" } }), /contains scripts/u],
    [
      "loose",
      (manifest) => ({
        ...manifest,
        optionalDependencies: {
          ...manifest.optionalDependencies,
          [PLATFORM_PACKAGES[1]]: `^${VERSION}`,
        },
      }),
      /does not pin @fallow-cli\/instrument-darwin-x64 to/u,
    ],
  ];
  for (const [label, change, message] of cases) {
    const { npm, published } = fakeNpm();
    const copy = withRootManifest(label, change);
    assert.throws(() => publish({ ...release, dir: copy, npm }), message);
    assert.equal(published.length, 0);
  }
});

test("publish refuses a tarball name that npm can read as a flag or a folder", () => {
  for (const [index, file] of [
    "--registry=x.tgz",
    "..",
    "../a.tgz",
    "package",
    "a&b.tgz",
  ].entries()) {
    const copy = join(dir, `name-${index}`);
    cpSync(out, copy, { recursive: true });
    const list = [{ ...tarballs[0], file }, ...tarballs.slice(1)];
    writeFileSync(join(copy, TARBALL_MANIFEST), JSON.stringify(list));
    assert.throws(
      () => publish({ ...release, dir: copy, npm: fakeNpm().npm }),
      /is not a tarball file name/u,
    );
  }
});

test("a second run of an old release does not move the dist-tag back", () => {
  const newer = fakeNpm({ [ROOT_PACKAGE]: { latest: "0.0.9", next: "0.1.0-rc.10" } });
  assert.throws(
    () => publish({ ...release, dir: out, npm: newer.npm }),
    /dist-tag next of @fallow-cli\/instrument is on 0\.1\.0-rc\.10/u,
  );
  assert.equal(newer.published.length, 0);
  const older = fakeNpm({ [ROOT_PACKAGE]: { latest: "0.2.0", next: "0.1.0-rc.2" } });
  publish({ ...release, dir: out, npm: older.npm });
  assert.equal(older.published.length, PACKAGES.length);
});

test("versions have the order of a release sequence", () => {
  const sequence = ["0.0.9", "0.1.0-rc.2", "0.1.0-rc.10", "0.1.0", "0.1.1-rc.0", "0.10.0", "1.0.0"];
  assert.deepEqual(sequence.toReversed().toSorted(compareVersions), sequence);
  assert.equal(compareVersions("0.1.0", "0.1.0"), 0);
  assert.throws(() => compareVersions("0.1.0-beta.1", "0.1.0"), /cannot compare/u);
});

test("a registry failure does not read as an unpublished version", () => {
  const npm = () => ({ status: 1, stdout: "", stderr: "npm error code E503\n" });
  assert.throws(() => npmField("a@1.0.0", "dist.integrity", npm), /E503/u);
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
