import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, before, test } from "node:test";

import { loaderWithVersion, pack } from "./pack.mjs";
import {
  PACKAGES,
  PACKAGE_ROOT,
  PLATFORM_PACKAGES,
  TARBALL_MANIFEST,
  readJson,
} from "./packages.mjs";
import { VERSION, addonName, writeAddons } from "./test-support/addons.mjs";

const SCRIPT = join(PACKAGE_ROOT, "scripts", "pack.mjs");

let dir;
let out;
let tarballs;

const packedFile = (file, path) =>
  execFileSync("tar", ["-xOf", join(out, file), `package/${path}`], { encoding: "utf8" });

before(() => {
  dir = mkdtempSync(join(tmpdir(), "instrument-pack-test-"));
  out = join(dir, "out");
  const addons = writeAddons(join(dir, "addons"));
  execFileSync(process.execPath, [SCRIPT, "--version", VERSION, "--addons", addons, "--out", out]);
  tarballs = readJson(join(out, TARBALL_MANIFEST));
});
after(() => rmSync(dir, { recursive: true, force: true }));

test("pack writes the release version into each of the nine packages", () => {
  assert.deepEqual(
    tarballs.map(({ name }) => name),
    PACKAGES,
  );
  const manifests = tarballs.map(({ file }) => JSON.parse(packedFile(file, "package.json")));
  assert.ok(manifests.every(({ version }) => version === VERSION));
  const root = manifests.at(-1);
  assert.equal("private" in root, false);
  assert.deepEqual(
    root.optionalDependencies,
    Object.fromEntries(PLATFORM_PACKAGES.map((name) => [name, VERSION])),
  );
  const trackedVersion = readJson(join(PACKAGE_ROOT, "package.json")).version;
  assert.doesNotMatch(
    packedFile(tarballs.at(-1).file, "index.js"),
    new RegExp(`${trackedVersion.replaceAll(".", "\\.")}(?!-rc\\.3)`, "u"),
  );
});

test("each platform tarball holds the addon of its own platform", () => {
  for (const { file, name } of tarballs.slice(0, -1)) {
    const manifest = JSON.parse(packedFile(file, "package.json"));
    const [os, cpu, abi] = name.split("instrument-")[1].split("-");
    assert.deepEqual([manifest.os, manifest.cpu], [[os], [cpu]], name);
    assert.deepEqual(manifest.libc, { gnu: ["glibc"], musl: ["musl"] }[abi], name);
    assert.equal(packedFile(file, addonName(name)), `addon of ${name}`);
  }
});

test("the tracked manifest does not name an unpublished package", () => {
  const manifest = readJson(join(PACKAGE_ROOT, "package.json"));
  assert.equal(manifest.private, true);
  assert.equal("optionalDependencies" in manifest, false);
});

test("pack fails on a missing or an unknown addon", () => {
  const missing = writeAddons(join(dir, "missing"), PLATFORM_PACKAGES.slice(1));
  assert.throws(() => pack({ version: VERSION, addons: missing, out: join(dir, "out-1") }), {
    code: "ENOENT",
  });
  const extra = writeAddons(join(dir, "extra"));
  writeFileSync(join(extra, "instrument.other.node"), "x");
  assert.throws(
    () => pack({ version: VERSION, addons: extra, out: join(dir, "out-2") }),
    /addons/u,
  );
});

test("the loader rewrite fails when it finds no version check", () => {
  assert.throws(() => loaderWithVersion("module.exports = {}", "0.1.0", VERSION), /0 checks/u);
});
