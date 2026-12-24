#!/usr/bin/env node
// Installs the tarballs of `pack.mjs` in an empty project and runs the tests of
// this package against that installation.
//
//   node scripts/test-tarballs.mjs --tarballs <dir> [--platform <platform>] [--bun]
//
// With --platform, the run fails when the host is another platform.

import { spawnSync } from "node:child_process";
import { cpSync, mkdtempSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { parseArgs } from "node:util";

import {
  PACKAGE_ROOT,
  PLATFORM_PACKAGES,
  ROOT_PACKAGE,
  TARBALL_MANIFEST,
  readJson,
} from "./packages.mjs";

const REFERENCE = "oxc-coverage-instrument";

const abi = () => {
  if (process.platform === "win32") return "-msvc";
  if (process.platform !== "linux") return "";
  return process.report.getReport().header.glibcVersionRuntime ? "-gnu" : "-musl";
};

const hostPackage = () => {
  const name = `${ROOT_PACKAGE}-${process.platform}-${process.arch}${abi()}`;
  if (!PLATFORM_PACKAGES.includes(name)) throw new Error(`no platform package ${name}`);
  return name;
};

const { values } = parseArgs({
  options: {
    tarballs: { type: "string" },
    platform: { type: "string" },
    bun: { type: "boolean", default: false },
  },
});
if (!values.tarballs) throw new Error("--tarballs is required");
const tarballs = resolve(values.tarballs);
const project = mkdtempSync(join(tmpdir(), "instrument-consumer-"));

const run = (command, args) => {
  console.log(`$ ${command} ${args.join(" ")}`);
  const { status, error } = spawnSync(command, args, {
    cwd: project,
    stdio: "inherit",
    // npm is a batch file on Windows, which only a shell starts.
    shell: process.platform === "win32" && command === "npm",
    env: { ...process.env, NAPI_RS_ENFORCE_VERSION_CHECK: "1" },
  });
  if (error) throw error;
  if (status !== 0) throw new Error(`${command} exited with ${status}`);
};

const npmInstall = (...args) =>
  run("npm", ["install", "--ignore-scripts", "--no-audit", "--no-fund", "--save-exact", ...args]);

try {
  writeFileSync(join(project, "package.json"), '{ "private": true }\n');
  const host = hostPackage();
  if (values.platform && host !== `${ROOT_PACKAGE}-${values.platform}`) {
    throw new Error(`the host needs ${host}, not the package of ${values.platform}`);
  }
  const fileOf = new Map(
    readJson(join(tarballs, TARBALL_MANIFEST)).map(({ name, file }) => [name, file]),
  );
  const { devDependencies } = readJson(join(PACKAGE_ROOT, "package.json"));
  npmInstall(`${REFERENCE}@${devDependencies[REFERENCE]}`);
  // Offline, so npm cannot take a package of this release from the registry.
  npmInstall("--offline", ...[ROOT_PACKAGE, host].map((name) => join(tarballs, fileOf.get(name))));

  const installed = readdirSync(join(project, "node_modules", "@fallow-cli")).toSorted();
  const expected = [ROOT_PACKAGE, host].map((name) => name.split("/")[1]);
  if (JSON.stringify(installed) !== JSON.stringify(expected)) {
    throw new Error(`npm installed ${installed.join(", ")}, expected ${expected.join(", ")}`);
  }

  cpSync(join(PACKAGE_ROOT, "test"), join(project, "test"), { recursive: true });
  run(process.execPath, ["--test", "test/*.test.mjs"]);
  if (values.bun) run("bun", ["--preload", "./test/bun/preload.mjs", "./test/bun/main.mjs"]);
  console.log(`the tarballs work on ${host}`);
} finally {
  rmSync(project, { recursive: true, force: true });
}
