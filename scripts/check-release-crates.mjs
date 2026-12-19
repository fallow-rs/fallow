#!/usr/bin/env node

// Fail when a crate of the publish list in release.yml does not exist on
// crates.io. Trusted publishing cannot create a crate, so the publish loop
// would stop at that crate after it published the crates before it.
//
// Usage: node scripts/check-release-crates.mjs

import { readFileSync, realpathSync } from "node:fs";
import { fileURLToPath } from "node:url";

const WORKFLOW = new URL("../.github/workflows/release.yml", import.meta.url);
const INDEX = "https://index.crates.io";
const ATTEMPTS = 3;
const TIMEOUT_MS = 15_000;

/** The crates of the publish loop, and the `fallow` crate that follows it. */
export const releaseCrates = (workflow) => {
  const list = workflow.match(/^\s*for crate in ([a-z0-9 -]+); do$/mu)?.[1];
  if (list === undefined) {
    throw new Error("release.yml has no `for crate in ...; do` publish loop");
  }
  return [...list.trim().split(/\s+/u), "fallow"];
};

/** True when crates.io has the crate, false for a 404. Other answers throw. */
const crateExists = async (crate, fetchIndex) => {
  // The index path of a name with four or more characters.
  const url = `${INDEX}/${crate.slice(0, 2)}/${crate.slice(2, 4)}/${crate}`;
  let failure;
  for (let attempt = 0; attempt < ATTEMPTS; attempt += 1) {
    try {
      const { status } = await fetchIndex(url, {
        method: "HEAD",
        signal: AbortSignal.timeout(TIMEOUT_MS),
      });
      if (status === 200 || status === 404) {
        return status === 200;
      }
      failure = `HTTP ${status}`;
    } catch (error) {
      failure = error instanceof Error ? error.message : String(error);
    }
  }
  throw new Error(`cannot read ${url}: ${failure}`);
};

export const missingCrates = async (crates, fetchIndex = fetch) => {
  const found = await Promise.all(crates.map((crate) => crateExists(crate, fetchIndex)));
  return crates.filter((_, index) => !found[index]);
};

const main = async () => {
  if (process.argv.length > 2) {
    console.error("Usage: node scripts/check-release-crates.mjs");
    return 2;
  }
  const crates = releaseCrates(readFileSync(WORKFLOW, "utf8"));
  const missing = await missingCrates(crates);
  for (const crate of missing) {
    console.error(
      `::error::${crate} does not exist on crates.io. Publish a first version by hand and add its trusted publisher.`,
    );
  }
  if (missing.length === 0) {
    console.log(`All ${crates.length} release crates exist on crates.io.`);
  }
  return missing.length === 0 ? 0 : 1;
};

if (process.argv[1] && realpathSync(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    process.exitCode = await main();
  } catch (error) {
    console.error(`::error::${error instanceof Error ? error.message : String(error)}`);
    process.exitCode = 2;
  }
}
