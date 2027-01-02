#!/usr/bin/env node
// Packs the root package and the platform packages of one release.
//
//   node scripts/pack.mjs --version <version> --addons <dir> --out <dir>
//
// <addons> holds the `instrument.<platform>.node` file of each platform. The
// script works in a temporary directory, so the tracked package.json keeps
// `private: true` and no dependency on an unpublished package.

import { execFileSync } from "node:child_process";
import {
  copyFileSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

import {
  PACKAGE_ROOT,
  PLATFORM_PACKAGES,
  ROOT_PACKAGE,
  TARBALL_MANIFEST,
  readJson,
} from "./packages.mjs";

const NAPI_CLI = join(PACKAGE_ROOT, "node_modules", "@napi-rs", "cli", "dist", "cli.js");

const writeJson = (path, value) => writeFileSync(path, `${JSON.stringify(value, null, 2)}\n`);

const assertSameList = (actual, expected, what) => {
  const [left, right] = [actual, expected].map((list) => JSON.stringify(list.toSorted()));
  if (left !== right) throw new Error(`${what}: got ${left}, expected ${right}`);
};

const platformReadme = (name) => `# ${name}

This package contains a native addon of
[\`${ROOT_PACKAGE}\`](https://www.npmjs.com/package/${ROOT_PACKAGE}).

Do not install this package directly. Install \`${ROOT_PACKAGE}\`. Your package
manager then installs the platform package for your system.
`;

/**
 * `napi build` writes the version of package.json into the loader, which
 * compares it with the version of the platform package.
 */
export const loaderWithVersion = (loader, from, to) => {
  const checks = loader.split(`!== '${from}'`).length - 1;
  const messages = loader.split(`expected ${from} but got`).length - 1;
  if (checks === 0 || checks !== messages) {
    throw new Error(`index.js has ${checks} checks and ${messages} messages for version ${from}`);
  }
  return loader
    .replaceAll(`!== '${from}'`, `!== '${to}'`)
    .replaceAll(`expected ${from} but got`, `expected ${to} but got`);
};

const packDirectory = (dir, out, expectedFiles) => {
  const output = execFileSync(
    "npm",
    ["pack", "--json", "--ignore-scripts", "--pack-destination", out],
    {
      cwd: dir,
      encoding: "utf8",
      stdio: ["ignore", "pipe", "inherit"],
      // npm is a batch file on Windows, which only a shell starts.
      shell: process.platform === "win32",
    },
  );
  const parsed = JSON.parse(output);
  const [{ name, version, filename, integrity, files }] = Array.isArray(parsed)
    ? parsed
    : Object.values(parsed);
  assertSameList(
    files.map(({ path }) => path),
    expectedFiles,
    `files of ${name}`,
  );
  return { file: filename, name, version, integrity };
};

const stageRoot = (stage, version) => {
  const {
    private: _private,
    scripts: _scripts,
    devDependencies: _devDependencies,
    ...manifest
  } = readJson(join(PACKAGE_ROOT, "package.json"));
  for (const file of manifest.files) copyFileSync(join(PACKAGE_ROOT, file), join(stage, file));
  const loader = readFileSync(join(stage, "index.js"), "utf8");
  writeFileSync(join(stage, "index.js"), loaderWithVersion(loader, manifest.version, version));
  writeJson(join(stage, "package.json"), {
    ...manifest,
    version,
    optionalDependencies: Object.fromEntries(PLATFORM_PACKAGES.map((name) => [name, version])),
  });
  return manifest;
};

const stagePlatform = (dir, addons) => {
  const { name, main } = readJson(join(dir, "package.json"));
  const addon = join(addons, main);
  if (statSync(addon).size === 0) throw new Error(`${main} is empty`);
  copyFileSync(addon, join(dir, main));
  copyFileSync(join(PACKAGE_ROOT, "LICENSE"), join(dir, "LICENSE"));
  writeFileSync(join(dir, "README.md"), platformReadme(name));
  return main;
};

export const pack = ({ version, addons, out }) => {
  const stage = mkdtempSync(join(tmpdir(), "instrument-pack-"));
  try {
    const root = stageRoot(stage, version);
    execFileSync(process.execPath, [NAPI_CLI, "create-npm-dirs", "--cwd", stage], {
      stdio: ["ignore", "ignore", "inherit"],
    });
    const dirs = readdirSync(join(stage, "npm")).map((dir) => join(stage, "npm", dir));
    const dirOf = new Map(dirs.map((dir) => [readJson(join(dir, "package.json")).name, dir]));
    assertSameList([...dirOf.keys()], [...PLATFORM_PACKAGES], "platform packages");

    mkdirSync(out, { recursive: true });
    if (readdirSync(out).length > 0) throw new Error(`${out} is not empty`);
    const mains = [];
    const tarballs = PLATFORM_PACKAGES.map((name) => {
      const dir = dirOf.get(name);
      const main = stagePlatform(dir, addons);
      mains.push(main);
      return packDirectory(dir, out, [main, "LICENSE", "README.md", "package.json"]);
    });
    assertSameList(readdirSync(addons), mains, "addons");
    rmSync(join(stage, "npm"), { recursive: true });
    tarballs.push(packDirectory(stage, out, [...root.files, "package.json"]));
    writeJson(join(out, TARBALL_MANIFEST), tarballs);
    return tarballs;
  } finally {
    rmSync(stage, { recursive: true, force: true });
  }
};

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const { values } = parseArgs({
    options: {
      version: { type: "string" },
      addons: { type: "string" },
      out: { type: "string" },
    },
  });
  const { version, addons, out } = values;
  if (!version || !addons || !out) throw new Error("--version, --addons and --out are required");
  for (const { file, integrity } of pack({ version, addons: resolve(addons), out: resolve(out) })) {
    console.log(`${integrity}  ${file}`);
  }
}
