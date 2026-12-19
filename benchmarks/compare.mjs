#!/usr/bin/env node
/**
 * Deep comparison of fallow vs knip results on real-world projects.
 * Outputs detailed diffs per issue category.
 */
import { existsSync, readdirSync } from "node:fs";
import { join, resolve, dirname, isAbsolute, relative } from "node:path";
import { fileURLToPath } from "node:url";

import { fallowFindings } from "../scripts/lib/fallow-report.mjs";
import { inlineOption, readBenchCounts } from "../scripts/lib/options.mjs";
import { runTool } from "../scripts/lib/tool-run.mjs";

const __dirname = dirname(fileURLToPath(import.meta.url));
const rootDir = resolve(__dirname, "..");
const args = process.argv.slice(2);
readBenchCounts(args, {}, { values: ["--fixtures", "--fallow-bin"] });
const fixturesDir = resolve(
  inlineOption(args, "--fixtures") ?? join(__dirname, "fixtures", "real-world"),
);
const fallowBinOption =
  inlineOption(args, "--fallow-bin") ?? join(rootDir, "target", "release", "fallow");
// A bare name stays a name, so the run looks it up on PATH.
const fallowBin = /[\\/]/.test(fallowBinOption) ? resolve(fallowBinOption) : fallowBinOption;
const knipBin = join(__dirname, "node_modules", ".bin", "knip");

function normalizeProjectPath(projectDir, value) {
  if (typeof value === "string") {
    return isAbsolute(value) ? relative(projectDir, value) : value;
  }
  if (value && typeof value === "object") {
    for (const key of ["path", "file", "filename"]) {
      if (key in value) return normalizeProjectPath(projectDir, value[key]);
    }
    if ("location" in value) return normalizeProjectPath(projectDir, value.location);
  }
  return String(value);
}

function parseJsonOutput(stdout) {
  return JSON.parse(stdout.trimStart().replace(/^\uFEFF/, ""));
}

const run = (cmd, cmdArgs, cwd) =>
  runTool(cmd, cmdArgs, {
    cwd,
    timeout: 300000,
    maxBuffer: 50 * 1024 * 1024,
    env: { ...process.env, NO_COLOR: "1", FORCE_COLOR: "0" },
    okStatuses: [0, 1],
  });

const failedProject = (reason) => {
  console.log(`  FAILED: ${reason}`);
  return { ok: false, reason };
};

const parseOutput = (tool, parse, result, dir) => {
  try {
    return { ok: true, value: parse(result.stdout, dir) };
  } catch (error) {
    return { ok: false, reason: `${tool} parse error: ${error.message}` };
  }
};

// Each compared fallow rule: the category in this report, and the key that
// identifies one finding in it.
const FALLOW_RULES = new Map([
  ["unused-file", ["unused_files", (f, path) => path(f.path)]],
  ["unused-export", ["unused_exports", (f, path) => `${path(f.path)}:${f.export_name}`]],
  ["unused-type", ["unused_types", (f, path) => `${path(f.path)}:${f.export_name}`]],
  ["unused-dependency", ["unused_dependencies", (f) => f.package_name]],
  ["unused-dev-dependency", ["unused_dev_dependencies", (f) => f.package_name]],
  ["unresolved-import", ["unresolved_imports", (f, path) => `${path(f.path)}:${f.specifier}`]],
  ["unlisted-dependency", ["unlisted_dependencies", (f) => f.package_name]],
  [
    "unused-enum-member",
    ["unused_enum_members", (f, path) => `${path(f.path)}:${f.parent_name}.${f.member_name}`],
  ],
  [
    "duplicate-export",
    ["duplicate_exports", (f, path) => `${f.export_name}@${f.locations.map(path).join(",")}`],
  ],
]);

const emptyCategories = () =>
  Object.fromEntries([...FALLOW_RULES.values()].map(([category]) => [category, new Set()]));

function parseFallow(stdout, projectDir) {
  const result = emptyCategories();
  const path = (value) => normalizeProjectPath(projectDir, value);
  for (const { rule, details } of fallowFindings(parseJsonOutput(stdout), "dead-code")) {
    const compared = FALLOW_RULES.get(rule);
    if (compared === undefined) continue;
    const [category, key] = compared;
    result[category].add(key(details, path));
  }
  return result;
}

// Knip 6 lists members as rows with a `namespace`. Knip 5 groups them by it.
const knipMemberNames = (members) =>
  Array.isArray(members)
    ? members.map(({ namespace, name }) => `${namespace}.${name}`)
    : Object.entries(members).flatMap(([namespace, rows]) =>
        rows.map(({ name }) => `${namespace}.${name}`),
      );

function parseKnip(stdout, _projectDir) {
  const data = parseJsonOutput(stdout);
  const result = emptyCategories();
  // Knip 5 lists unused files at the root, Knip 6 in the rows.
  for (const f of data.files ?? []) result.unused_files.add(f);
  // Knip "issues" = per-file issues
  for (const issue of data.issues ?? []) {
    if (issue.files?.length > 0) result.unused_files.add(issue.file);
    for (const d of issue.dependencies ?? []) result.unused_dependencies.add(d.name);
    for (const d of issue.devDependencies ?? []) result.unused_dev_dependencies.add(d.name);
    for (const e of issue.exports ?? []) result.unused_exports.add(`${issue.file}:${e.name}`);
    for (const t of issue.types ?? []) result.unused_types.add(`${issue.file}:${t.name}`);
    for (const u of issue.unresolved ?? [])
      result.unresolved_imports.add(`${issue.file}:${u.name}`);
    for (const u of issue.unlisted ?? [])
      result.unlisted_dependencies.add(`${issue.file}:${u.name}`);
    for (const name of knipMemberNames(issue.enumMembers ?? []))
      result.unused_enum_members.add(`${issue.file}:${name}`);
    for (const d of (issue.duplicates ?? []).flat())
      result.duplicate_exports.add(`${d.name}@${issue.file}`);
  }
  return result;
}

function diffSets(fallowSet, knipSet) {
  const onlyFallow = [...fallowSet].filter((x) => !knipSet.has(x)).toSorted();
  const onlyKnip = [...knipSet].filter((x) => !fallowSet.has(x)).toSorted();
  const both = [...fallowSet].filter((x) => knipSet.has(x)).toSorted();
  return { onlyFallow, onlyKnip, both };
}

function printCategory(name, fallowSet, knipSet) {
  const { onlyFallow, onlyKnip, both } = diffSets(fallowSet, knipSet);
  if (both.length === 0 && onlyFallow.length === 0 && onlyKnip.length === 0) return;
  console.log(`\n  ### ${name}`);
  console.log(
    `  Both: ${both.length} | Only fallow: ${onlyFallow.length} | Only knip: ${onlyKnip.length}`,
  );
  if (onlyFallow.length > 0) {
    console.log(`  --- Only in fallow (${onlyFallow.length}):`);
    for (const item of onlyFallow.slice(0, 30)) console.log(`    + ${item}`);
    if (onlyFallow.length > 30) console.log(`    ... and ${onlyFallow.length - 30} more`);
  }
  if (onlyKnip.length > 0) {
    console.log(`  --- Only in knip (${onlyKnip.length}):`);
    for (const item of onlyKnip.slice(0, 30)) console.log(`    - ${item}`);
    if (onlyKnip.length > 30) console.log(`    ... and ${onlyKnip.length - 30} more`);
  }
}

function compareProject(name, dir) {
  console.log(`\n${"=".repeat(60)}`);
  console.log(`PROJECT: ${name}`);
  console.log(`${"=".repeat(60)}`);

  const fr = run(fallowBin, ["dead-code", "--quiet", "--format", "json", "--no-cache"], dir);
  if (!fr.ok) return failedProject(`fallow: ${fr.reason}`);
  const kr = run(knipBin, ["--reporter", "json"], dir);
  if (!kr.ok) return failedProject(`knip: ${kr.reason}`);

  const fallowParsed = parseOutput("fallow", parseFallow, fr, dir);
  if (!fallowParsed.ok) return failedProject(fallowParsed.reason);
  const knipParsed = parseOutput("knip", parseKnip, kr, dir);
  if (!knipParsed.ok) return failedProject(knipParsed.reason);
  const fallow = fallowParsed.value;
  const knip = knipParsed.value;

  const summary = {};
  for (const cat of Object.keys(fallow)) {
    const { onlyFallow, onlyKnip, both } = diffSets(fallow[cat], knip[cat]);
    summary[cat] = { both: both.length, onlyFallow: onlyFallow.length, onlyKnip: onlyKnip.length };
    printCategory(cat, fallow[cat], knip[cat]);
  }
  return { ok: true, summary };
}

if (!existsSync(fixturesDir)) {
  console.error("No real-world fixtures. Run: npm run download-fixtures");
  process.exit(1);
}

const results = {};
for (const p of readdirSync(fixturesDir)
  .filter((x) => existsSync(join(fixturesDir, x, "package.json")))
  .toSorted()) {
  results[p] = compareProject(p, join(fixturesDir, p));
}

const printSummary = (project, summary) => {
  console.log(`${project}:`);
  for (const [cat, counts] of Object.entries(summary)) {
    if (counts.both === 0 && counts.onlyFallow === 0 && counts.onlyKnip === 0) continue;
    const knipComparable = counts.both + counts.onlyKnip;
    const pct =
      knipComparable > 0 ? `${((counts.both / knipComparable) * 100).toFixed(0)}%` : "n/a";
    console.log(
      `  ${cat}: agree=${counts.both} fallow-only=${counts.onlyFallow} knip-only=${counts.onlyKnip} (${pct} knip coverage)`,
    );
  }
};

// Final summary table
console.log(`\n${"=".repeat(60)}`);
console.log("OVERALL SUMMARY");
console.log(`${"=".repeat(60)}\n`);
const entries = Object.entries(results);
for (const [project, result] of entries) {
  if (result.ok) printSummary(project, result.summary);
}
const failed = entries.filter(([, result]) => !result.ok);
if (failed.length > 0) {
  console.log("\nFailed projects:");
  for (const [project, result] of failed) console.log(`  ${project}: ${result.reason}`);
}
if (failed.length === entries.length) {
  console.error("compare: no project gave a usable report");
  process.exit(1);
}
