#!/usr/bin/env node
// Publishes the tarballs of `pack.mjs`, the root package last.
//
//   node scripts/publish.mjs --tarballs <dir> --version <version> --tag <dist-tag>
//
// The script uses only Node.js built-ins and `npm`, because the release job
// that holds the npm identity installs no dependency. A version that npm has
// with the same bytes is skipped, so a second run continues a partial release.

import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { basename, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

import { PACKAGES, TARBALL_MANIFEST, readJson } from "./packages.mjs";

const runNpm = (args, options) => spawnSync("npm", args, { encoding: "utf8", ...options });

/** The integrity of a version on npm, or null when npm does not have the version. */
export const publishedIntegrity = (spec, npm = runNpm) => {
  const { status, stdout, stderr } = npm(["view", spec, "dist.integrity", "--json"]);
  if (status === 0 && stdout.trim() !== "") return JSON.parse(stdout);
  // npm gives E404 for an unknown package and for an unknown version. Each
  // other failure must not read as "not published".
  if (status === 0 || /\bE404\b/u.test(`${stdout}${stderr}`)) return null;
  throw new Error(`npm view ${spec} failed:\n${stderr}`);
};

/** The tarballs in publish order, after a check of their names, version and bytes. */
export const readTarballs = (dir, version) => {
  const tarballs = readJson(join(dir, TARBALL_MANIFEST));
  const names = tarballs.map(({ name }) => name);
  if (JSON.stringify(names) !== JSON.stringify(PACKAGES)) {
    throw new Error(`the tarballs are ${names.join(", ")}, expected ${PACKAGES.join(", ")}`);
  }
  for (const { file, name, version: packed, integrity } of tarballs) {
    if (packed !== version) throw new Error(`${name} has version ${packed}, expected ${version}`);
    if (file !== basename(file)) throw new Error(`${file} is not a file name`);
    const digest = createHash("sha512")
      .update(readFileSync(join(dir, file)))
      .digest("base64");
    if (integrity !== `sha512-${digest}`) throw new Error(`${file} does not match its integrity`);
  }
  return tarballs;
};

export const publish = ({ dir, version, tag, provenance, npm = runNpm, log = console.log }) => {
  if ((tag === "latest") === version.includes("-") || !["latest", "next"].includes(tag)) {
    throw new Error(`version ${version} must not use the dist-tag ${tag}`);
  }
  for (const { file, name, integrity } of readTarballs(dir, version)) {
    const spec = `${name}@${version}`;
    const published = publishedIntegrity(spec, npm);
    if (published === integrity) {
      log(`${spec} is on npm with the same bytes, skipped`);
      continue;
    }
    if (published !== null) throw new Error(`${spec} is on npm with other bytes: ${published}`);
    log(`publish ${spec}`);
    const args = ["publish", join(dir, file), "--access", "public", "--tag", tag];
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
