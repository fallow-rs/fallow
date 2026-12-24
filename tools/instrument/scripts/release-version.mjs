#!/usr/bin/env node
// Checks the version input of the release workflow and selects the dist-tag.
//
//   node scripts/release-version.mjs <version>
//
// Prints `version=<version>` and `npm_tag=<tag>`, the form of $GITHUB_OUTPUT.

import { readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

import { PACKAGE_ROOT, readJson } from "./packages.mjs";

const STABLE = /^(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)$/u;
const RC_SUFFIX = /^-rc\.(?:0|[1-9]\d*)$/u;

/**
 * The version is that of package.json, or a release candidate of it. A release
 * candidate needs no commit, so it can test the packages of a version before
 * that version exists.
 */
export const resolveRelease = (input, manifestVersion) => {
  if (!STABLE.test(manifestVersion)) {
    throw new Error(`package.json has version ${manifestVersion}, expected MAJOR.MINOR.PATCH`);
  }
  if (input === manifestVersion) return { version: input, npmTag: "latest" };
  if (input.startsWith(manifestVersion) && RC_SUFFIX.test(input.slice(manifestVersion.length))) {
    return { version: input, npmTag: "next" };
  }
  throw new Error(
    `version ${JSON.stringify(input)} is not ${manifestVersion} or ${manifestVersion}-rc.N`,
  );
};

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const manifest = readJson(join(PACKAGE_ROOT, "package.json"));
  const cargo = readFileSync(join(PACKAGE_ROOT, "Cargo.toml"), "utf8");
  const cargoVersion = /^version = "([^"]+)"/mu.exec(cargo)?.[1];
  if (cargoVersion !== manifest.version) {
    throw new Error(`Cargo.toml has version ${cargoVersion}, package.json ${manifest.version}`);
  }
  const { version, npmTag } = resolveRelease(process.argv[2] ?? "", manifest.version);
  console.log(`version=${version}\nnpm_tag=${npmTag}`);
}
