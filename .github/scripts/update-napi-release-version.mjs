// Update crates/napi/package.json and crates/napi/index.js to the release
// version before packing the NAPI root tarball.
//
// Usage:
//   node .github/scripts/update-napi-release-version.mjs --version <semver>
//     [--package-json <path>] [--index-js <path>]
//
// napi-rs embeds the package version string into every platform binding check
// in index.js (guarded by NAPI_RS_ENFORCE_VERSION_CHECK). Updating only
// package.json leaves index.js expecting the previous release, which rejects
// the native binding of the same release when version enforcement is enabled.

import { readFileSync, realpathSync, writeFileSync } from "node:fs";
import { pathToFileURL } from "node:url";
import { parseArgs } from "node:util";

const SEMVER_RE = /^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?$/u;
const COMPARE_RE = /bindingPackageVersion !== '([^']+)'/gu;
const MESSAGE_RE = /expected ([^\s`']+) but got \$\{bindingPackageVersion\}/gu;

const isManagedOptionalDep = (key) =>
  key.startsWith("@fallow-cli/fallow-node") ||
  key === "fallow-type-aware" ||
  key === "fallow-similar-code";

/** Updates the version fields in a NAPI package.json string. */
export const updateNapiPackageJson = (source, version) => {
  const pkg = JSON.parse(source);
  pkg.version = version;
  if (pkg.optionalDependencies) {
    for (const key of Object.keys(pkg.optionalDependencies)) {
      if (isManagedOptionalDep(key)) {
        pkg.optionalDependencies[key] = version;
      }
    }
  }
  return `${JSON.stringify(pkg, null, 2)}\n`;
};

/** Rewrites every embedded binding version check in crates/napi/index.js. */
export const updateNapiIndexJs = (source, version) => {
  let compareCount = 0;
  let messageCount = 0;

  let updated = source.replace(COMPARE_RE, () => {
    compareCount += 1;
    return `bindingPackageVersion !== '${version}'`;
  });

  updated = updated.replace(MESSAGE_RE, () => {
    messageCount += 1;
    return `expected ${version} but got \${bindingPackageVersion}`;
  });

  if (compareCount === 0 || messageCount === 0) {
    throw new Error(
      `Expected embedded NAPI version checks in index.js, found ${compareCount} comparisons and ${messageCount} messages.`,
    );
  }
  if (compareCount !== messageCount) {
    throw new Error(
      `Mismatched NAPI version checks in index.js: ${compareCount} comparisons vs ${messageCount} messages.`,
    );
  }

  for (const match of updated.matchAll(COMPARE_RE)) {
    if (match[1] !== version) {
      throw new Error(`Stale comparison version '${match[1]}' remained in index.js.`);
    }
  }
  for (const match of updated.matchAll(MESSAGE_RE)) {
    if (match[1] !== version) {
      throw new Error(`Stale message version '${match[1]}' remained in index.js.`);
    }
  }

  return { updated, count: compareCount };
};

export const main = (argv = process.argv.slice(2)) => {
  const { values } = parseArgs({
    args: argv,
    options: {
      version: { type: "string" },
      "package-json": { type: "string", default: "crates/napi/package.json" },
      "index-js": { type: "string", default: "crates/napi/index.js" },
    },
  });

  const version = values.version;
  if (!version || !SEMVER_RE.test(version)) {
    console.error("usage: update-napi-release-version.mjs --version <semver>");
    return 2;
  }

  const pkgPath = values["package-json"];
  const indexPath = values["index-js"];

  const nextPkg = updateNapiPackageJson(readFileSync(pkgPath, "utf8"), version);
  const { updated: nextIndex, count } = updateNapiIndexJs(readFileSync(indexPath, "utf8"), version);

  writeFileSync(pkgPath, nextPkg);
  writeFileSync(indexPath, nextIndex);
  process.stdout.write(
    `Updated ${pkgPath} and ${count} version checks in ${indexPath} to ${version}\n`,
  );
  return 0;
};

const isEntryPoint = () =>
  process.argv[1] !== undefined &&
  import.meta.url === pathToFileURL(realpathSync(process.argv[1])).href;

if (isEntryPoint()) {
  process.exitCode = main();
}
