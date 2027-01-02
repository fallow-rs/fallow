#!/usr/bin/env node
// Publishes the tarballs of `pack.mjs`, the root package last.
//
//   node scripts/publish.mjs --tarballs <dir> --version <version> --tag <dist-tag>
//
// The script uses only Node.js built-ins and `npm`, because the release job
// that holds the npm identity installs no dependency. It skips a version that
// npm has with the same bytes, so a second run continues a partial release.

import { execFileSync, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { basename, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

import {
  PACKAGES,
  PLATFORM_PACKAGES,
  ROOT_PACKAGE,
  TARBALL_MANIFEST,
  readJson,
} from "./packages.mjs";

const runNpm = (args, options) =>
  spawnSync("npm", args, {
    encoding: "utf8",
    // npm is a batch file on Windows, which only a shell starts.
    shell: process.platform === "win32",
    ...options,
  });

/** A field of a package or a version on npm, or null when npm does not have it. */
export const npmField = (spec, field, npm = runNpm) => {
  const { status, stdout, stderr } = npm(["view", spec, field, "--json"]);
  if (status === 0 && stdout.trim() !== "") return JSON.parse(stdout);
  // npm gives E404 for an unknown package and for an unknown version. Each
  // other failure must not read as "not published".
  if (status === 0 || /\bE404\b/u.test(`${stdout}${stderr}`)) return null;
  throw new Error(`npm view ${spec} failed:\n${stderr}`);
};

/** Orders `MAJOR.MINOR.PATCH` and `MAJOR.MINOR.PATCH-rc.N`, a candidate before its release. */
export const compareVersions = (left, right) => {
  const [a, b] = [left, right].map((version) => {
    const parts = /^(\d+)\.(\d+)\.(\d+)(?:-rc\.(\d+))?$/u.exec(version);
    if (!parts) throw new Error(`cannot compare the version ${version}`);
    return parts.slice(1).map((part) => (part === undefined ? Infinity : Number(part)));
  });
  const index = a.findIndex((part, position) => part !== b[position]);
  return index === -1 ? 0 : Math.sign(a[index] - b[index]);
};

// npm publishes the name and the version of this file, not those of the
// tarball list or of the file name.
const packedManifest = (path) =>
  JSON.parse(execFileSync("tar", ["-xOf", path, "package/package.json"], { encoding: "utf8" }));

const isTarballName = (file) =>
  file === basename(file) && !file.startsWith("-") && file.endsWith(".tgz");

/** Refuses a root package with a script, or without an exact pin of each platform package. */
const assertRootManifest = (file, manifest, version) => {
  if (manifest.private) throw new Error(`${file} is private`);
  if (Object.keys(manifest.scripts ?? {}).length > 0) throw new Error(`${file} contains scripts`);
  const pins = manifest.optionalDependencies ?? {};
  const unpinned = PLATFORM_PACKAGES.filter((name) => pins[name] !== version);
  if (unpinned.length > 0) {
    throw new Error(`${file} does not pin ${unpinned.join(", ")} to ${version}`);
  }
};

/** The tarballs in publish order, after a check of their names, version and bytes. */
export const readTarballs = (dir, version) => {
  const tarballs = readJson(resolve(dir, TARBALL_MANIFEST));
  const names = tarballs.map(({ name }) => name);
  if (JSON.stringify(names) !== JSON.stringify(PACKAGES)) {
    throw new Error(`the tarballs are ${names.join(", ")}, expected ${PACKAGES.join(", ")}`);
  }
  for (const { file, name, version: packed, integrity } of tarballs) {
    if (packed !== version) throw new Error(`${name} has version ${packed}, expected ${version}`);
    if (!isTarballName(file)) throw new Error(`${file} is not a tarball file name`);
    const tarballPath = resolve(dir, file);
    const digest = createHash("sha512").update(readFileSync(tarballPath)).digest("base64");
    if (integrity !== `sha512-${digest}`) throw new Error(`${file} does not match its integrity`);
    const manifest = packedManifest(tarballPath);
    if (manifest.name !== name || manifest.version !== version) {
      throw new Error(`${file} contains ${manifest.name}@${manifest.version}`);
    }
    if (name === ROOT_PACKAGE) assertRootManifest(file, manifest, version);
  }
  return tarballs;
};

export const publish = ({ dir, version, tag, provenance, npm = runNpm, log = console.log }) => {
  if ((tag === "latest") === version.includes("-") || !["latest", "next"].includes(tag)) {
    throw new Error(`version ${version} must not use the dist-tag ${tag}`);
  }
  const tarballs = readTarballs(dir, version);
  // A publication moves the dist-tag. A late second run of an old release must
  // not move it back from a newer one.
  for (const { name } of tarballs) {
    const current = npmField(name, "dist-tags", npm)?.[tag];
    if (current && compareVersions(current, version) > 0) {
      throw new Error(`the dist-tag ${tag} of ${name} is on ${current}, newer than ${version}`);
    }
  }
  for (const { file, name, integrity } of tarballs) {
    const spec = `${name}@${version}`;
    const published = npmField(spec, "dist.integrity", npm);
    if (published === integrity) {
      log(`${spec} is on npm with the same bytes, skipped`);
      continue;
    }
    if (published !== null) throw new Error(`${spec} is on npm with other bytes: ${published}`);
    log(`publish ${spec}`);
    const args = ["publish", resolve(dir, file), "--access", "public", "--tag", tag];
    args.push("--ignore-scripts", ...(provenance ? ["--provenance"] : []));
    // The terminal stays connected, because npm asks for a second factor there.
    if (npm(args, { stdio: "inherit" }).status !== 0) {
      throw new Error(`npm did not publish ${spec}. Run the command again to continue.`);
    }
  }
};

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const { values } = parseArgs({
    options: {
      tarballs: { type: "string" },
      version: { type: "string" },
      tag: { type: "string" },
    },
  });
  const { tarballs, version, tag } = values;
  if (!tarballs || !version || !tag) {
    throw new Error("--tarballs, --version and --tag are required");
  }
  // npm can make a provenance statement only in a CI job with an OIDC identity.
  const provenance = process.env.GITHUB_ACTIONS === "true";
  publish({ dir: resolve(tarballs), version, tag, provenance });
}
