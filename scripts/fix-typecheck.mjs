#!/usr/bin/env node
import {
  cpSync,
  existsSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  readlinkSync,
  realpathSync,
  rmSync,
  statSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, isAbsolute, join, relative, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

import { cargoFallowBin } from "./cargo-target.mjs";
import { runCliMain } from "./cli-main.mjs";
import { correlateNearbyEdits, normalizeFixEdit } from "./fix-typecheck/correlation.mjs";
import { diffDiagnostics, parseTypecheckDiagnostics } from "./fix-typecheck/diagnostics.mjs";
import { parseOptions } from "./lib/options.mjs";
import { parseJsonReport, runTool } from "./lib/tool-run.mjs";

const SCRIPT_DIR = dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = resolve(SCRIPT_DIR, "..");

const SKIPPED_COPY_DIRS = new Set([".git", ".fallow"]);
const VALID_TYPECHECK_EXIT_CODES = new Set([0, 1, 2]);
const MAX_BUFFER = 64 * 1024 * 1024;

export const REMOVE_DEPENDENCY_LIMITATION =
  "remove_dependency edits package.json without reinstalling node_modules, so type errors from removed packages are not detected until dependencies are reinstalled.";

const OPTION_SPEC = {
  "--project": { key: "project", type: "string" },
  "--corpus": { key: "corpus", type: "string" },
  "--root-dir": { key: "rootDir", type: "string" },
  "--bin": { key: "bin", type: "string" },
  "--fallow-bin": { key: "fallowBin", type: "string" },
  "--out": { key: "out", type: "string" },
  "--typecheck-cwd": { key: "typecheckCwd", type: "string" },
  "--typecheck-arg": { key: "typecheckArgs", type: "string", repeat: true },
  "--in-place": { key: "inPlace", type: "flag" },
};

export const parseArgs = (argv) => {
  const options = parseOptions(argv, OPTION_SPEC, {
    project: null,
    corpus: null,
    rootDir: null,
    bin: null,
    fallowBin: null,
    out: null,
    typecheckCwd: null,
    typecheckArgs: null,
    inPlace: false,
  });
  return {
    ...options,
    fallowBin: options.bin ?? options.fallowBin ?? process.env.FALLOW_BIN ?? null,
  };
};

export const findFallowBin = (explicit) => {
  if (explicit) {
    return explicit;
  }
  for (const candidate of [
    cargoFallowBin(REPO_ROOT, "release"),
    cargoFallowBin(REPO_ROOT, "debug"),
  ]) {
    if (existsSync(candidate)) {
      return candidate;
    }
  }
  return "fallow";
};

export const findDefaultTscBin = (projectDir) => {
  const binName = process.platform === "win32" ? "tsc.cmd" : "tsc";
  const candidates = [
    join(projectDir, "node_modules", ".bin", binName),
    join(REPO_ROOT, "node_modules", ".bin", binName),
  ];
  for (const candidate of candidates) {
    if (existsSync(candidate)) {
      return candidate;
    }
  }
  return "tsc";
};

const readGitCommit = (projectDir) => {
  const result = runTool("git", ["rev-parse", "HEAD"], { cwd: projectDir });
  return result.ok ? result.stdout.trim() : null;
};

const isInsideDir = (candidate, parentDir) => {
  const rel = relative(parentDir, candidate);
  return rel === "" || (!rel.startsWith("..") && !isAbsolute(rel));
};

const symlinkTypeFor = (targetPath) => {
  if (process.platform !== "win32") {
    return undefined;
  }
  try {
    return statSync(targetPath).isDirectory() ? "junction" : "file";
  } catch {
    return "file";
  }
};

const copyRebasedSymlink = (srcPath, dstPath, canonicalSourceRoot, targetRoot) => {
  const rawTarget = readlinkSync(srcPath);
  let resolvedTarget;
  try {
    resolvedTarget = realpathSync(srcPath);
  } catch {
    resolvedTarget = resolve(dirname(srcPath), rawTarget);
  }

  if (isInsideDir(resolvedTarget, canonicalSourceRoot)) {
    const rebasedTarget = join(targetRoot, relative(canonicalSourceRoot, resolvedTarget));
    symlinkSync(rebasedTarget, dstPath, symlinkTypeFor(resolvedTarget));
    return;
  }

  symlinkSync(resolvedTarget, dstPath, symlinkTypeFor(resolvedTarget));
};

/**
 * Mirrors a `node_modules` directory into the working copy: skips `.cache` so
 * compiler caches stay isolated, rebases symlinks targeting files inside the
 * project root (such as workspace packages), and links external packages.
 */
const mirrorNodeModules = (srcNodeModules, dstNodeModules, canonicalSourceRoot, targetRoot) => {
  mkdirSync(dstNodeModules, { recursive: true });
  for (const entry of readdirSync(srcNodeModules, { withFileTypes: true })) {
    if (entry.name === ".cache") {
      continue;
    }
    const srcPath = join(srcNodeModules, entry.name);
    const dstPath = join(dstNodeModules, entry.name);
    const stat = lstatSync(srcPath);

    if (stat.isSymbolicLink()) {
      copyRebasedSymlink(srcPath, dstPath, canonicalSourceRoot, targetRoot);
      continue;
    }

    if (stat.isDirectory() && entry.name.startsWith("@")) {
      mirrorNodeModules(srcPath, dstPath, canonicalSourceRoot, targetRoot);
      continue;
    }

    symlinkSync(srcPath, dstPath, symlinkTypeFor(srcPath));
  }
};

/**
 * Copies `sourceDir` into `targetDir`, skipping `.git` and `.fallow`,
 * rebasing project-local symlinks into `targetDir`, and isolating `node_modules`.
 */
const copyProjectTree = (sourceDir, targetDir, canonicalSourceRoot, targetRoot) => {
  mkdirSync(targetDir, { recursive: true });
  for (const entry of readdirSync(sourceDir, { withFileTypes: true })) {
    if (SKIPPED_COPY_DIRS.has(entry.name)) {
      continue;
    }
    const srcPath = join(sourceDir, entry.name);
    const dstPath = join(targetDir, entry.name);
    const stat = lstatSync(srcPath);

    if (entry.name === "node_modules" && stat.isDirectory() && !stat.isSymbolicLink()) {
      mirrorNodeModules(srcPath, dstPath, canonicalSourceRoot, targetRoot);
      continue;
    }

    if (stat.isSymbolicLink()) {
      copyRebasedSymlink(srcPath, dstPath, canonicalSourceRoot, targetRoot);
    } else if (stat.isDirectory()) {
      copyProjectTree(srcPath, dstPath, canonicalSourceRoot, targetRoot);
    } else {
      cpSync(srcPath, dstPath);
    }
  }
};

const defaultRunTypecheck = ({ cwd, argv }) => {
  const result = runTool(argv[0], argv.slice(1), {
    cwd,
    maxBuffer: MAX_BUFFER,
    okStatuses: [0, 1, 2],
  });
  return {
    status: result.status,
    stdout: result.stdout,
    stderr: result.stderr,
    error: result.spawnError ?? (result.timedOut ? "timed out" : result.signal),
  };
};

const formatFallowFailure = (step, result) => {
  const parsed = parseJsonReport(result.stdout);
  if (parsed.ok) {
    const message = parsed.value.error ?? parsed.value.message;
    if (typeof message === "string" && message.trim()) {
      return `${step} failed: ${message.trim()}`;
    }
  }
  const detail = result.stderr.trim() || result.stdout.trim() || result.reason || "unknown error";
  return `${step} failed: ${detail}`;
};

const defaultRunFallowFix = ({ workDir, fallowBin, planDir }) => {
  const dryRunArgs = ["fix", "--dry-run", "--root", workDir, "--format", "json", "--quiet"];
  const dryRun = runTool(fallowBin, dryRunArgs, { maxBuffer: MAX_BUFFER, okStatuses: [0] });
  if (!dryRun.ok) {
    throw new Error(formatFallowFailure("fallow fix --dry-run", dryRun));
  }
  const dryParsed = parseJsonReport(dryRun.stdout);
  if (!dryParsed.ok) {
    throw new Error(`fallow fix --dry-run emitted invalid JSON: ${dryParsed.error}`);
  }

  const planPath = join(planDir, "plan.json");
  writeFileSync(planPath, dryRun.stdout, "utf8");

  const applyArgs = [
    "fix",
    "--plan",
    planPath,
    "--yes",
    "--root",
    workDir,
    "--format",
    "json",
    "--quiet",
  ];
  const apply = runTool(fallowBin, applyArgs, { maxBuffer: MAX_BUFFER, okStatuses: [0] });
  if (!apply.ok) {
    throw new Error(formatFallowFailure("fallow fix --plan", apply));
  }
  const applyParsed = parseJsonReport(apply.stdout);
  if (!applyParsed.ok) {
    throw new Error(`fallow fix --plan emitted invalid JSON: ${applyParsed.error}`);
  }

  return {
    dryRun: dryParsed.value,
    apply: applyParsed.value,
  };
};

const resolveTypecheckCwd = (rawCwd, canonicalProjectDir, workDir) => {
  if (!rawCwd || rawCwd === ".") {
    return workDir;
  }
  if (isAbsolute(rawCwd)) {
    const canonicalCwd = existsSync(rawCwd) ? realpathSync(rawCwd) : resolve(rawCwd);
    if (isInsideDir(canonicalCwd, canonicalProjectDir)) {
      return join(workDir, relative(canonicalProjectDir, canonicalCwd));
    }
    if (isInsideDir(canonicalCwd, workDir)) {
      return canonicalCwd;
    }
    throw new Error(`typecheck.cwd escapes project directory: ${rawCwd}`);
  }
  const resolved = resolve(workDir, rawCwd);
  if (!isInsideDir(resolved, workDir)) {
    throw new Error(`typecheck.cwd escapes project directory: ${rawCwd}`);
  }
  return resolved;
};

const executeTypecheck = (runTypecheck, { workDir, canonicalProjectDir, typecheck }) => {
  const cwd = resolveTypecheckCwd(typecheck.cwd, canonicalProjectDir, workDir);
  const result = runTypecheck({ cwd, argv: typecheck.argv, workDir });

  if (result.error) {
    throw new Error(`typecheck failed to run: ${result.error}`);
  }
  if (result.status === null || result.status === undefined) {
    throw new Error("typecheck did not return an exit status");
  }

  const combinedOutput = [result.stdout ?? "", result.stderr ?? ""].filter(Boolean).join("\n");
  if (!VALID_TYPECHECK_EXIT_CODES.has(result.status)) {
    const detail = combinedOutput.trim().split("\n")[0] || `exit status ${result.status}`;
    throw new Error(`typecheck exited with unexpected status ${result.status}: ${detail}`);
  }

  const diagnostics = parseTypecheckDiagnostics(combinedOutput, {
    projectRoot: workDir,
    typecheckCwd: cwd,
  });

  if (result.status !== 0 && diagnostics.length === 0) {
    const detail = combinedOutput.trim().split("\n")[0] || `exit status ${result.status}`;
    throw new Error(`typecheck exited with status ${result.status} without diagnostics: ${detail}`);
  }

  return diagnostics;
};

const extractAppliedEdits = (fixReport) => {
  const rawFixes = Array.isArray(fixReport?.fixes) ? fixReport.fixes : [];
  return rawFixes
    .filter((entry) => entry && entry.skipped !== true && entry.applied === true)
    .map(normalizeFixEdit);
};

const countEditsByType = (appliedEdits) => {
  const counts = new Map();
  for (const edit of appliedEdits) {
    counts.set(edit.type, (counts.get(edit.type) ?? 0) + 1);
  }
  return Object.fromEntries([...counts.entries()].toSorted(([a], [b]) => a.localeCompare(b)));
};

const resolveTypecheckConfig = (projectDir, typecheck) => {
  if (typecheck) {
    if (!Array.isArray(typecheck.argv) || typecheck.argv.length === 0) {
      throw new Error("typecheck.argv must be a non-empty array");
    }
    return {
      cwd: typecheck.cwd ?? ".",
      argv: typecheck.argv,
    };
  }
  return {
    cwd: ".",
    argv: [findDefaultTscBin(projectDir), "--noEmit", "--pretty", "false"],
  };
};

/**
 * Runs typecheck before and after `fallow fix` on one project and returns the
 * structured diff report. Operates in a temporary working copy by default.
 */
export const runFixTypecheck = ({
  projectDir,
  projectName = null,
  typecheck = null,
  fallowBin = null,
  inPlace = false,
  commit = undefined,
  runTypecheck = defaultRunTypecheck,
  runFallowFix = defaultRunFallowFix,
}) => {
  const resolvedProjectDir = resolve(projectDir);
  if (!existsSync(resolvedProjectDir)) {
    throw new Error(`project directory does not exist: ${resolvedProjectDir}`);
  }
  const canonicalProjectDir = realpathSync(resolvedProjectDir);

  const name = projectName ?? basename(resolvedProjectDir);
  const resolvedCommit = commit === undefined ? readGitCommit(resolvedProjectDir) : commit;
  const resolvedTypecheck = resolveTypecheckConfig(resolvedProjectDir, typecheck);
  const resolvedBin = findFallowBin(fallowBin);

  const scratchRoot = realpathSync(mkdtempSync(join(tmpdir(), "fallow-fix-typecheck-")));
  const planDir = join(scratchRoot, "plan");
  mkdirSync(planDir, { recursive: true });

  const workDir = inPlace ? canonicalProjectDir : join(scratchRoot, "work");
  try {
    if (!inPlace) {
      copyProjectTree(canonicalProjectDir, workDir, canonicalProjectDir, workDir);
    }

    const beforeDiagnostics = executeTypecheck(runTypecheck, {
      workDir,
      canonicalProjectDir,
      typecheck: resolvedTypecheck,
    });

    const fixResult = runFallowFix({
      workDir,
      fallowBin: resolvedBin,
      planDir,
    });
    const appliedEdits = extractAppliedEdits(fixResult?.apply ?? fixResult);

    const afterDiagnostics = executeTypecheck(runTypecheck, {
      workDir,
      canonicalProjectDir,
      typecheck: resolvedTypecheck,
    });

    const addedDiagnostics = diffDiagnostics(beforeDiagnostics, afterDiagnostics);
    const newErrors = addedDiagnostics.map((diag) => ({
      file: diag.file,
      code: diag.code,
      message: diag.message,
      nearby_edits: correlateNearbyEdits(diag, appliedEdits, workDir),
    }));

    return {
      project: name,
      commit: resolvedCommit,
      baseline_errors: beforeDiagnostics.length,
      after_errors: afterDiagnostics.length,
      edits: countEditsByType(appliedEdits),
      new_errors: newErrors,
      limitations: [REMOVE_DEPENDENCY_LIMITATION],
    };
  } finally {
    rmSync(scratchRoot, { recursive: true, force: true });
  }
};

const corpusEntryLabel = (entry) =>
  entry.id ??
  entry.name ??
  entry.project ??
  entry.path ??
  entry.dir ??
  entry.root ??
  entry.fixture ??
  "unknown";

const resolveCorpusProjectDir = (entry, manifestDir, rootDir) => {
  const rawPath = entry.path ?? entry.dir ?? entry.root ?? entry.fixture;
  if (rawPath) {
    if (isAbsolute(rawPath)) {
      return rawPath;
    }
    return resolve(rootDir ?? manifestDir, rawPath);
  }
  const id = entry.id ?? entry.name ?? entry.project;
  if (id && rootDir) {
    return resolve(rootDir, id);
  }
  throw new Error(`corpus entry is missing a project path: ${JSON.stringify(entry)}`);
};

const readCorpusEntries = (data) => {
  if (Array.isArray(data)) {
    return data;
  }
  if (data && typeof data === "object" && Array.isArray(data.projects)) {
    return data.projects;
  }
  throw new Error("invalid corpus manifest: expected an array or an object with a projects array");
};

/**
 * Runs fix-typecheck across a corpus manifest. Projects lacking a `typecheck`
 * member are skipped and listed without failing the run.
 */
export const runCorpusFixTypecheck = ({
  manifestPath,
  manifest = null,
  rootDir = null,
  fallowBin = null,
  inPlace = false,
  runTypecheck = defaultRunTypecheck,
  runFallowFix = defaultRunFallowFix,
}) => {
  const resolvedManifestPath = manifestPath ? resolve(manifestPath) : null;
  const manifestDir = resolvedManifestPath ? dirname(resolvedManifestPath) : process.cwd();
  const data = manifest ?? JSON.parse(readFileSync(resolvedManifestPath, "utf8"));
  const entries = readCorpusEntries(data);

  const projects = [];
  const skipped = [];

  for (const entry of entries) {
    if (!entry || typeof entry !== "object" || Array.isArray(entry)) {
      throw new Error(`invalid corpus entry: ${JSON.stringify(entry)}`);
    }
    const label = corpusEntryLabel(entry);
    if (!entry.typecheck) {
      skipped.push({
        project: label,
        reason: "missing typecheck configuration",
      });
      continue;
    }

    const projectDir = resolveCorpusProjectDir(entry, manifestDir, rootDir);
    const report = runFixTypecheck({
      projectDir,
      projectName: label,
      typecheck: entry.typecheck,
      fallowBin,
      inPlace,
      runTypecheck,
      runFallowFix,
    });
    projects.push(report);
  }

  const failed = projects.filter((report) => report.new_errors.length > 0).length;
  const totalNewErrors = projects.reduce((sum, report) => sum + report.new_errors.length, 0);

  return {
    schema_version: 1,
    projects,
    skipped,
    summary: {
      total: entries.length,
      checked: projects.length,
      passed: projects.length - failed,
      failed,
      skipped: skipped.length,
      total_new_errors: totalNewErrors,
    },
    limitations: [REMOVE_DEPENDENCY_LIMITATION],
  };
};

const emitReport = (report, outPath) => {
  const serialized = `${JSON.stringify(report, null, 2)}\n`;
  if (outPath) {
    const resolvedOut = resolve(outPath);
    mkdirSync(dirname(resolvedOut), { recursive: true });
    writeFileSync(resolvedOut, serialized, "utf8");
    return;
  }
  process.stdout.write(serialized);
};

export const main = (argv = process.argv.slice(2)) => {
  const options = parseArgs(argv);
  if (options.project && options.corpus) {
    throw new Error("pass either --project or --corpus, not both");
  }
  if (!options.project && !options.corpus) {
    throw new Error("missing required --project <dir> or --corpus <manifest.json>");
  }

  if (options.corpus) {
    const report = runCorpusFixTypecheck({
      manifestPath: options.corpus,
      rootDir: options.rootDir,
      fallowBin: options.fallowBin,
      inPlace: options.inPlace,
    });
    emitReport(report, options.out);
    return report.summary.failed > 0 ? 1 : 0;
  }

  const typecheck = options.typecheckArgs
    ? { cwd: options.typecheckCwd ?? ".", argv: options.typecheckArgs }
    : options.typecheckCwd
      ? {
          cwd: options.typecheckCwd,
          argv: [findDefaultTscBin(resolve(options.project)), "--noEmit", "--pretty", "false"],
        }
      : null;

  const report = runFixTypecheck({
    projectDir: options.project,
    typecheck,
    fallowBin: options.fallowBin,
    inPlace: options.inPlace,
  });
  emitReport(report, options.out);
  return report.new_errors.length > 0 ? 1 : 0;
};

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  runCliMain(() => main());
}
