#!/usr/bin/env node

// Fail a pull request when a cache version or schema version bump of the
// branch no longer changes the value on the current base. The base can make
// the same bump after the fork: git then merges the two equal edits with no
// conflict, and a warm cache of the old format matches the new version.

import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

import { runCliMain } from "./cli-main.mjs";
import { git } from "./ship-git.mjs";
import {
  constantValue,
  formatVersionChange,
  lostVersionChanges,
  versionChanges,
} from "./version-constants.mjs";

// Constants that moved to another file or name, oldest place first. One branch
// can have a constant at its old place while the other has it at the new one.
// The check reads such a constant at each place, so a move is no bump and a
// bump at either place counts.
export const MOVED_VERSIONS = [
  [
    { file: "crates/extract/src/cache/types.rs", name: "DUPES_CACHE_VERSION" },
    { file: "crates/extract/src/cache/types.rs", name: "DUPLICATION_CACHE_VERSION" },
  ],
  [
    { file: "crates/output/src/dupes.rs", name: "DUPES_SCHEMA_VERSION" },
    { file: "crates/output/src/duplication.rs", name: "DUPLICATION_SCHEMA_VERSION" },
  ],
  ...[
    [
      "SECURITY_BASE_SNAPSHOT_CACHE_VERSION",
      "crates/cli/src/security.rs",
      "crates/engine/src/programmatic/runtime/security.rs",
    ],
    [
      "BUNDLE_MANIFEST_SCHEMA_VERSION",
      "crates/api/src/type_aware/setup_store.rs",
      "crates/engine/src/type_aware_setup.rs",
    ],
    [
      "REGRESSION_SCHEMA_VERSION",
      "crates/cli/src/regression/counts.rs",
      "crates/engine/src/programmatic/runtime/gates/counts.rs",
    ],
    [
      "CACHE_SCHEMA_VERSION",
      "crates/cli/src/update_check.rs",
      "crates/connect/src/update_check.rs",
    ],
    ["CONFIG_SCHEMA_VERSION", "crates/cli/src/telemetry.rs", "crates/connect/src/telemetry.rs"],
    ["TELEMETRY_SCHEMA_VERSION", "crates/cli/src/telemetry.rs", "crates/connect/src/telemetry.rs"],
    [
      "LICENSE_STATUS_SCHEMA_VERSION",
      "crates/cli/src/license/mod.rs",
      "crates/connect/src/license/mod.rs",
    ],
    [
      "RUNTIME_COVERAGE_SCHEMA_VERSION",
      "crates/cli/src/coverage/analyze.rs",
      "crates/coverage-runner/src/coverage/analyze.rs",
    ],
    [
      "SETUP_STATE_SCHEMA_VERSION",
      "crates/cli/src/coverage/mod.rs",
      "crates/coverage-runner/src/coverage/mod.rs",
    ],
  ].map(([name, ...files]) => files.map((file) => ({ file, name }))),
];

const placesOf = ({ file, name }) =>
  MOVED_VERSIONS.find((places) =>
    places.some((place) => place.file === file && place.name === name),
  );

/** Map a moved constant to its newest `{ file, name }` entry in `MOVED_VERSIONS`. */
export const normalizeVersionChange = (change) => {
  const places = placesOf(change);
  return places === undefined ? change : { ...change, ...places.at(-1) };
};

/** The value of a moved constant at `ref`. The newest place wins. */
const movedValue = (cwd, ref, places) => {
  for (const place of places.toReversed()) {
    const value = constantValue(cwd, ref, place);
    if (value !== null) {
      return value;
    }
  }
  return null;
};

/** The version changes of one commit, with each moved constant at its newest place. */
const commitChanges = (cwd, commit) => {
  const changes = new Map();
  for (const change of versionChanges(cwd, `${commit}^`, commit)) {
    const places = placesOf(change);
    const entry =
      places === undefined
        ? change
        : {
            ...places.at(-1),
            from: movedValue(cwd, `${commit}^`, places),
            to: movedValue(cwd, commit, places),
          };
    // A move without a new value is no change of the branch.
    if (entry.from !== entry.to) {
      changes.set(`${entry.file}\0${entry.name}`, entry);
    }
  }
  return changes;
};

const USAGE = `Usage: node scripts/check-version-bumps.mjs --base <ref> [--head <ref>]

Find each *CACHE_VERSION and *SCHEMA_VERSION constant that the commits of
<head> change (the non-merge commits that <base> does not contain). Fail
when <head> has the same value as <base> for such a constant. <head>
defaults to HEAD.`;

/**
 * The net version changes of the non-merge commits reachable from `head` and
 * not from `base` or `extraExcludes`: the first old value and the last new
 * value of each constant. A merge of the base into the branch moves the
 * merge base past an equal bump, so the merge base cannot show the bumps of
 * the branch.
 */
export const branchVersionBumps = (cwd, base, head, extraExcludes = []) => {
  const excludes = [base, ...extraExcludes].filter(Boolean);
  const commits = git(cwd, ["rev-list", "--no-merges", "--reverse", head, "--not", ...excludes])
    .split("\n")
    .filter((commit) => commit !== "");
  const net = new Map();
  for (const commit of commits) {
    for (const [key, change] of commitChanges(cwd, commit)) {
      net.set(key, net.has(key) ? { ...change, from: net.get(key).from } : change);
    }
  }
  // A removal shares no version with a new format, and a reverted bump is
  // no bump.
  return [...net.values()].filter(({ from, to }) => to !== null && from !== to);
};

/**
 * The bumps of the branch for which `head` has the same value as `base`.
 */
export const staleVersionBumps = (cwd, base, head) => {
  const bumps = branchVersionBumps(cwd, base, head);
  const unchanged = lostVersionChanges(bumps, versionChanges(cwd, base, head));
  return bumps.filter((bump) => {
    const places = placesOf(bump);
    return places === undefined
      ? unchanged.includes(bump)
      : movedValue(cwd, base, places) === movedValue(cwd, head, places);
  });
};

const main = () => {
  const { values } = parseArgs({
    options: { base: { type: "string" }, head: { type: "string", default: "HEAD" } },
  });
  if (values.base === undefined) {
    console.error(USAGE);
    return 2;
  }
  const stale = staleVersionBumps(process.cwd(), values.base, values.head);
  if (stale.length === 0) {
    console.log(`Version constants: each bump still changes the value on ${values.base}.`);
    return 0;
  }
  console.error(
    [
      `Version bumps of the branch that no longer change the value on ${values.base}:`,
      ...stale.map(formatVersionChange),
      `Set each constant above the value on ${values.base}.`,
    ].join("\n"),
  );
  return 1;
};

if (process.argv[1] !== undefined && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  runCliMain(main);
}
