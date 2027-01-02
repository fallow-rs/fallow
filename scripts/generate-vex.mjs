#!/usr/bin/env node
// Build .vex/openvex.json from the `[[IgnoredVulns]]` entries in every
// osv-scanner.toml. Each ignore carries a written reason, so each one becomes
// a `not_affected` statement. Pass --check to fail when the file is stale.
import { execFileSync } from "node:child_process";
import { readFileSync, realpathSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

import { parseIgnoredVulns } from "./lib/osv-toml.mjs";

const OUTPUT = ".vex/openvex.json";
const PRODUCT = "pkg:github/fallow-rs/fallow";
const FIXED_TIMESTAMP = "2026-10-19T00:00:00Z";

/** Collect deduplicated VEX entries from `{ file, toml }` pairs, failing on missing or conflicting reasons. */
export const collectVexEntries = (sources) => {
  const entries = new Map();
  for (const { file, toml } of sources) {
    for (const { id, reason } of parseIgnoredVulns(toml, file)) {
      if (typeof reason !== "string" || reason.trim().length === 0) {
        throw new Error(`${file}: IgnoredVulns entry ${id} is missing a reason`);
      }
      const previous = entries.get(id);
      if (previous && previous.reason !== reason) {
        throw new Error(
          `${file}: IgnoredVulns entry ${id} has a conflicting reason (already defined in ${previous.files.join(", ")})`,
        );
      }
      const files = previous ? [...new Set([...previous.files, file])].toSorted() : [file];
      entries.set(id, { id, reason, files });
    }
  }
  return entries;
};

const main = () => {
  const tomlFiles = execFileSync(
    "git",
    ["ls-files", "-z", "--", "**/osv-scanner.toml", "osv-scanner.toml"],
    {
      encoding: "utf8",
    },
  )
    .split("\0")
    .filter(Boolean)
    .toSorted();

  const entries = collectVexEntries(
    tomlFiles.map((file) => ({ file, toml: readFileSync(file, "utf8") })),
  );

  const document = {
    "@context": "https://openvex.dev/ns/v0.2.0",
    "@id": "https://github.com/fallow-rs/fallow/blob/main/.vex/openvex.json",
    author: "fallow maintainers",
    timestamp: FIXED_TIMESTAMP,
    version: 1,
    statements: [...entries.values()]
      .toSorted((a, b) => a.id.localeCompare(b.id))
      .map(({ id, reason, files }) => ({
        vulnerability: { name: id },
        products: [{ "@id": PRODUCT }],
        status: "not_affected",
        justification: "vulnerable_code_not_in_execute_path",
        impact_statement: `${reason} Source: ${files.join(", ")}`,
      })),
  };
  const rendered = `${JSON.stringify(document, null, 2)}\n`;

  if (process.argv.includes("--check")) {
    let current = "";
    try {
      current = readFileSync(OUTPUT, "utf8");
    } catch {}
    if (current !== rendered) {
      console.error(`${OUTPUT} is stale. Run: node scripts/generate-vex.mjs`);
      process.exit(1);
    }
  } else {
    writeFileSync(OUTPUT, rendered);
  }
};

const isDirectRun = () => {
  try {
    return (
      process.argv[1] !== undefined &&
      realpathSync(process.argv[1]) === realpathSync(fileURLToPath(import.meta.url))
    );
  } catch {
    return false;
  }
};

if (isDirectRun()) main();
