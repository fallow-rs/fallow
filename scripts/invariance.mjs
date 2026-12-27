#!/usr/bin/env node
import {
  cpSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  realpathSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, extname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

import { cargoFallowBin } from "./cargo-target.mjs";
import { runCliMain } from "./cli-main.mjs";
import { parseOptions } from "./lib/options.mjs";
import { parseJsonReport, runTool } from "./lib/tool-run.mjs";

const SCRIPT_DIR = dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = resolve(SCRIPT_DIR, "..");

export const DEFAULT_REPORT_PATH = "invariance-report.json";
export const DEFAULT_CLOCK_EPOCH = "1700000000";
export const DEFAULT_THREADS = 8;
export const SUPPORTED_TRANSFORMATIONS = ["threads", "cache", "root", "crlf", "bom"];

const SKIPPED_COPY_ENTRIES = new Set([".git", ".fallow"]);
const SKIPPED_TRANSFORM_DIRS = new Set([".git", ".fallow", "node_modules"]);
const FALLOW_CONFIG_FILES = [
  ".fallowrc.json",
  ".fallowrc.jsonc",
  "fallow.toml",
  ".fallow.toml",
  "fallow.config.ts",
  "fallow.config.mts",
  "fallow.config.js",
  "fallow.config.mjs",
];
const WORKSPACE_ROOT_MARKERS = [...FALLOW_CONFIG_FILES, "package.json", "pnpm-workspace.yaml"];
const BINARY_EXTENSIONS = new Set([
  ".7z",
  ".avif",
  ".bmp",
  ".bz2",
  ".db",
  ".dll",
  ".dylib",
  ".eot",
  ".exe",
  ".gif",
  ".gz",
  ".ico",
  ".jpeg",
  ".jpg",
  ".mov",
  ".mp3",
  ".mp4",
  ".node",
  ".ogg",
  ".otf",
  ".pdf",
  ".png",
  ".so",
  ".sqlite",
  ".tar",
  ".tgz",
  ".ttf",
  ".wasm",
  ".wav",
  ".webm",
  ".webp",
  ".woff",
  ".woff2",
  ".xz",
  ".zip",
]);
const UTF8_BOM_BYTES = Buffer.from([0xef, 0xbb, 0xbf]);
const UTF8_DECODER = new TextDecoder("utf-8", { fatal: true });
const BINARY_PROBE_BYTES = 8192;
const MAX_OUTPUT_BUFFER = 64 * 1024 * 1024;
const PATH_SEPARATOR = /[\\/]/;
const NON_NEGATIVE_INTEGER = /^\d+$/;

const createDefaultOptions = () => ({
  projectDirs: [],
  projects: [],
  fallowBin: null,
  report: DEFAULT_REPORT_PATH,
  exceptions: null,
  transformations: null,
  threads: DEFAULT_THREADS,
  clockEpoch: DEFAULT_CLOCK_EPOCH,
});

const OPTION_SPEC = {
  "--project-dir": { key: "projectDirs", type: "string", repeat: true },
  "--project": { key: "projects", type: "string", repeat: true },
  "--fallow-bin": { key: "fallowBin", type: "string" },
  "--report": { key: "report", type: "string" },
  "--exceptions": { key: "exceptions", type: "string" },
  "--transformations": { key: "transformations", type: "string" },
  "--threads": { key: "threads", type: "positiveInt" },
  "--clock-epoch": { key: "clockEpoch", type: "string" },
};

const splitNamedProject = (value) => {
  const index = value.indexOf("=");
  if (index <= 0 || index === value.length - 1) {
    throw new Error("--project must look like id=/path/to/project");
  }
  const id = value.slice(0, index).trim();
  const rawPath = value.slice(index + 1).trim();
  if (!id || !rawPath) {
    throw new Error("--project must have non-empty id and path");
  }
  return { id, dir: resolve(rawPath) };
};

const parseTransformationList = (raw) => {
  if (!raw) {
    return [...SUPPORTED_TRANSFORMATIONS];
  }
  const names = raw
    .split(",")
    .map((item) => item.trim())
    .filter(Boolean);
  if (names.length === 0) {
    throw new Error("--transformations must name at least one transformation");
  }
  const supported = new Set(SUPPORTED_TRANSFORMATIONS);
  const seen = new Set();
  const result = [];
  for (const name of names) {
    if (!supported.has(name)) {
      throw new Error(
        `Unknown transformation: ${name} (expected one of: ${SUPPORTED_TRANSFORMATIONS.join(", ")})`,
      );
    }
    if (!seen.has(name)) {
      seen.add(name);
      result.push(name);
    }
  }
  return result;
};

export const parseArgs = (argv) => {
  const parsed = parseOptions(argv, OPTION_SPEC, createDefaultOptions());
  if (!NON_NEGATIVE_INTEGER.test(parsed.clockEpoch)) {
    throw new Error("--clock-epoch must be a non-negative integer");
  }
  const targets = [];
  const usedIds = new Set();

  const registerTarget = (baseId, dir) => {
    let id = baseId;
    let suffix = 2;
    while (usedIds.has(id)) {
      id = `${baseId}-${suffix}`;
      suffix += 1;
    }
    usedIds.add(id);
    targets.push({ id, dir });
  };

  for (const rawDir of parsed.projectDirs) {
    if (!rawDir.trim()) {
      throw new Error("--project-dir must be a non-empty path");
    }
    const dir = resolve(rawDir);
    registerTarget(basename(dir), dir);
  }
  for (const entry of parsed.projects) {
    const { id, dir } = splitNamedProject(entry);
    registerTarget(id, dir);
  }

  return {
    targets,
    fallowBin: parsed.fallowBin,
    report: parsed.report,
    exceptions: parsed.exceptions,
    transformations: parseTransformationList(parsed.transformations),
    threads: parsed.threads,
    clockEpoch: parsed.clockEpoch,
  };
};

export const loadExceptions = (filePath) => {
  if (!filePath) {
    return [];
  }
  const resolved = resolve(filePath);
  const data = JSON.parse(readFileSync(resolved, "utf8"));
  if (!data || typeof data !== "object" || data.schema_version !== 1) {
    throw new Error(`Invalid exceptions file ${filePath}: expected schema_version 1`);
  }
  if (!Array.isArray(data.exceptions)) {
    throw new Error(`Invalid exceptions file ${filePath}: expected exceptions array`);
  }
  return data.exceptions.map((entry, index) => {
    if (
      !entry ||
      typeof entry !== "object" ||
      typeof entry.project !== "string" ||
      entry.project.length === 0 ||
      typeof entry.transformation !== "string" ||
      entry.transformation.length === 0 ||
      typeof entry.reason !== "string" ||
      entry.reason.length === 0
    ) {
      throw new Error(
        `Invalid exception at index ${index} in ${filePath}: project, transformation, and reason must be non-empty strings`,
      );
    }
    return {
      project: entry.project,
      transformation: entry.transformation,
      reason: entry.reason,
    };
  });
};

export const findException = (exceptions, projectId, transformation) =>
  exceptions.find(
    (entry) =>
      (entry.project === "*" || entry.project === projectId) &&
      (entry.transformation === "*" || entry.transformation === transformation),
  ) ?? null;

export const validateDeadCodeReport = (report) => {
  if (!report || typeof report !== "object" || Array.isArray(report)) {
    return "report must be a JSON object";
  }
  if (report.kind !== "dead-code") {
    return `unexpected report kind: ${String(report.kind)}`;
  }
  if (!Array.isArray(report.findings)) {
    return "report is missing findings array";
  }
  for (let index = 0; index < report.findings.length; index += 1) {
    const finding = report.findings[index];
    if (
      !finding ||
      typeof finding !== "object" ||
      typeof finding.finding_id !== "string" ||
      finding.finding_id.length === 0
    ) {
      return `finding at index ${index} is missing a non-empty finding_id`;
    }
  }
  return null;
};

/**
 * Removes the two per-run nondeterministic fields (`elapsed_ms` and
 * `_meta.telemetry.analysis_run_id`) from a dead-code JSON report without
 * altering any other field or key ordering.
 */
export const normalizeReport = (report) => {
  const normalized = structuredClone(report);
  delete normalized.elapsed_ms;
  if (
    normalized._meta &&
    typeof normalized._meta === "object" &&
    normalized._meta.telemetry &&
    typeof normalized._meta.telemetry === "object"
  ) {
    delete normalized._meta.telemetry.analysis_run_id;
  }
  return normalized;
};

const multisetDiff = (referenceItems, variantItems) => {
  const refCounts = new Map();
  const varCounts = new Map();
  for (const item of referenceItems) {
    refCounts.set(item, (refCounts.get(item) ?? 0) + 1);
  }
  for (const item of variantItems) {
    varCounts.set(item, (varCounts.get(item) ?? 0) + 1);
  }

  const onlyReference = [];
  const onlyVariant = [];
  for (const [item, count] of refCounts) {
    const extra = count - (varCounts.get(item) ?? 0);
    for (let index = 0; index < extra; index += 1) {
      onlyReference.push(item);
    }
  }
  for (const [item, count] of varCounts) {
    const extra = count - (refCounts.get(item) ?? 0);
    for (let index = 0; index < extra; index += 1) {
      onlyVariant.push(item);
    }
  }
  return {
    onlyReference: onlyReference.toSorted(),
    onlyVariant: onlyVariant.toSorted(),
  };
};

const formatFindingDescriptor = (finding) => {
  const id = finding.finding_id;
  const path = finding?.location?.path ?? "";
  const line = finding?.location?.line;
  const loc = line === undefined || line === null ? path : `${path}:${line}`;
  return `${id} (${loc}) ${JSON.stringify(finding)}`;
};

const collectFieldDiffs = (refValue, varValue, path, onlyReference, onlyVariant) => {
  if (Object.is(refValue, varValue)) {
    return;
  }
  const refIsObj = refValue !== null && typeof refValue === "object";
  const varIsObj = varValue !== null && typeof varValue === "object";
  if (!refIsObj || !varIsObj || Array.isArray(refValue) !== Array.isArray(varValue)) {
    onlyReference.push(`${path}=${JSON.stringify(refValue)}`);
    onlyVariant.push(`${path}=${JSON.stringify(varValue)}`);
    return;
  }
  if (Array.isArray(refValue)) {
    if (JSON.stringify(refValue) !== JSON.stringify(varValue)) {
      onlyReference.push(`${path}=${JSON.stringify(refValue)}`);
      onlyVariant.push(`${path}=${JSON.stringify(varValue)}`);
    }
    return;
  }
  const keys = new Set([...Object.keys(refValue), ...Object.keys(varValue)]);
  for (const key of [...keys].toSorted()) {
    const nextPath = path ? `${path}.${key}` : key;
    const hasRef = Object.hasOwn(refValue, key);
    const hasVar = Object.hasOwn(varValue, key);
    if (!hasRef) {
      onlyVariant.push(`${nextPath}=${JSON.stringify(varValue[key])}`);
    } else if (!hasVar) {
      onlyReference.push(`${nextPath}=${JSON.stringify(refValue[key])}`);
    } else {
      collectFieldDiffs(refValue[key], varValue[key], nextPath, onlyReference, onlyVariant);
    }
  }
};

export const compareNormalizedJson = (referenceReport, variantReport) => {
  const refError = validateDeadCodeReport(referenceReport);
  if (refError) {
    return {
      equal: false,
      only_reference: [],
      only_variant: [],
      reason: `invalid reference report: ${refError}`,
    };
  }
  const varError = validateDeadCodeReport(variantReport);
  if (varError) {
    return {
      equal: false,
      only_reference: [],
      only_variant: [],
      reason: `invalid variant report: ${varError}`,
    };
  }

  const normalizedRef = normalizeReport(referenceReport);
  const normalizedVar = normalizeReport(variantReport);
  const refJson = JSON.stringify(normalizedRef);
  const varJson = JSON.stringify(normalizedVar);

  if (Buffer.compare(Buffer.from(refJson, "utf8"), Buffer.from(varJson, "utf8")) === 0) {
    return { equal: true, only_reference: [], only_variant: [] };
  }

  const refFindings = normalizedRef.findings.map(formatFindingDescriptor);
  const varFindings = normalizedVar.findings.map(formatFindingDescriptor);
  const findingDiff = multisetDiff(refFindings, varFindings);

  if (findingDiff.onlyReference.length > 0 || findingDiff.onlyVariant.length > 0) {
    return {
      equal: false,
      only_reference: findingDiff.onlyReference,
      only_variant: findingDiff.onlyVariant,
    };
  }

  const onlyReference = [];
  const onlyVariant = [];
  collectFieldDiffs(normalizedRef, normalizedVar, "$", onlyReference, onlyVariant);
  if (onlyReference.length === 0 && onlyVariant.length === 0) {
    onlyReference.push("json-key-order-or-serialization-differs");
    onlyVariant.push("json-key-order-or-serialization-differs");
  }
  return {
    equal: false,
    only_reference: onlyReference.toSorted(),
    only_variant: onlyVariant.toSorted(),
  };
};

const defaultFallowBin = (explicit) => {
  if (explicit) {
    return PATH_SEPARATOR.test(explicit) ? resolve(explicit) : explicit;
  }
  for (const candidate of [cargoFallowBin(REPO_ROOT, "release"), cargoFallowBin(REPO_ROOT)]) {
    if (existsSync(candidate)) {
      return candidate;
    }
  }
  return "fallow";
};

const buildRunEnv = ({ clockEpoch, cacheDir }) => {
  const env = {
    ...process.env,
    FALLOW_SUGGESTIONS: "off",
    FALLOW_CLOCK_EPOCH: clockEpoch,
  };
  if (cacheDir) {
    env.FALLOW_CACHE_DIR = cacheDir;
  } else {
    delete env.FALLOW_CACHE_DIR;
  }
  return env;
};

export const runFallowDeadCode = ({
  fallowBin,
  projectDir,
  threads = 1,
  noCache = true,
  cacheDir = null,
  clockEpoch = DEFAULT_CLOCK_EPOCH,
}) => {
  const args = ["dead-code", "--root", projectDir, "--format", "json", "--quiet"];
  if (noCache) {
    args.push("--no-cache");
  }
  args.push("--threads", String(threads));

  const result = runTool(fallowBin, args, {
    cwd: projectDir,
    env: buildRunEnv({ clockEpoch, cacheDir }),
    okStatuses: [0, 1],
    maxBuffer: MAX_OUTPUT_BUFFER,
  });
  if (!result.ok) {
    const detail = result.stderr.trim() || result.reason;
    return { ok: false, error: detail };
  }
  const parsed = parseJsonReport(result.stdout);
  if (!parsed.ok) {
    return { ok: false, error: parsed.error };
  }
  const validationError = validateDeadCodeReport(parsed.value);
  if (validationError) {
    return { ok: false, error: validationError };
  }
  return { ok: true, report: parsed.value };
};

const hasAnyFile = (dir, names) => names.some((name) => existsSync(join(dir, name)));

const findAncestorMarker = (startDir, markers) => {
  let current = dirname(realpathSync(startDir));
  while (true) {
    for (const marker of markers) {
      const candidate = join(current, marker);
      if (existsSync(candidate)) {
        return candidate;
      }
    }
    const parent = dirname(current);
    if (parent === current) {
      return null;
    }
    current = parent;
  }
};

export const assertCleanTempAncestry = (tempDir) => {
  const marker = findAncestorMarker(tempDir, WORKSPACE_ROOT_MARKERS);
  if (marker) {
    throw new Error(
      `Temporary directory ${tempDir} sits under workspace or config marker ${marker}`,
    );
  }
};

export const hasInheritedAncestorConfig = (projectDir) => {
  const realDir = realpathSync(projectDir);
  if (hasAnyFile(realDir, FALLOW_CONFIG_FILES)) {
    return false;
  }
  return findAncestorMarker(realDir, FALLOW_CONFIG_FILES) !== null;
};

export const copyProjectDirectory = (sourceDir, destDir) => {
  // Resolve symlinks on the root so cpSync copies a real directory instead of
  // creating a symlink back to the original project tree.
  const realSource = realpathSync(sourceDir);
  mkdirSync(dirname(destDir), { recursive: true });
  cpSync(realSource, destDir, {
    recursive: true,
    verbatimSymlinks: true,
    filter: (sourcePath) => {
      if (sourcePath === realSource) {
        return true;
      }
      return !SKIPPED_COPY_ENTRIES.has(basename(sourcePath));
    },
  });
};

const formatDiffOutcome = (diff) => {
  const outcome = {
    status: diff.equal ? "pass" : "fail",
    only_reference: diff.only_reference,
    only_variant: diff.only_variant,
  };
  if (diff.reason) {
    outcome.reason = diff.reason;
  }
  return outcome;
};

const runThreadsVariant = ({ fallowBin, target, referenceReport, options }) => {
  const variant = runFallowDeadCode({
    fallowBin,
    projectDir: target.dir,
    threads: options.threads,
    noCache: true,
    clockEpoch: options.clockEpoch,
  });
  if (!variant.ok) {
    return {
      status: "fail",
      only_reference: [],
      only_variant: [],
      reason: `threads variant failed: ${variant.error}`,
    };
  }
  return formatDiffOutcome(compareNormalizedJson(referenceReport, variant.report));
};

const runCacheVariant = ({ fallowBin, target, referenceReport, options }) => {
  const cacheDir = mkdtempSync(join(tmpdir(), "fallow-invariance-cache-"));
  try {
    const cold = runFallowDeadCode({
      fallowBin,
      projectDir: target.dir,
      threads: 1,
      noCache: false,
      cacheDir,
      clockEpoch: options.clockEpoch,
    });
    if (!cold.ok) {
      return {
        status: "fail",
        only_reference: [],
        only_variant: [],
        reason: `cold cache run failed: ${cold.error}`,
      };
    }
    const warm = runFallowDeadCode({
      fallowBin,
      projectDir: target.dir,
      threads: 1,
      noCache: false,
      cacheDir,
      clockEpoch: options.clockEpoch,
    });
    if (!warm.ok) {
      return {
        status: "fail",
        only_reference: [],
        only_variant: [],
        reason: `warm cache run failed: ${warm.error}`,
      };
    }

    const warmDiff = compareNormalizedJson(referenceReport, warm.report);
    if (!warmDiff.equal) {
      return formatDiffOutcome(warmDiff);
    }
    const coldDiff = compareNormalizedJson(referenceReport, cold.report);
    if (!coldDiff.equal) {
      return {
        ...formatDiffOutcome(coldDiff),
        reason: coldDiff.reason ?? "cold cache run differed from reference",
      };
    }
    return { status: "pass", only_reference: [], only_variant: [] };
  } finally {
    rmSync(cacheDir, { recursive: true, force: true });
  }
};

const runRootVariant = ({ fallowBin, target, isolatedReferenceReport, options }) => {
  const tempBase = mkdtempSync(join(tmpdir(), "fallow-invariance-root-"));
  try {
    assertCleanTempAncestry(tempBase);
    // Two additional parent directories under an isolated temp root keep the
    // copy outside any ancestor workspace manifest.
    const nestedDir = join(tempBase, "nested-parent-1", "nested-parent-2", "project");
    copyProjectDirectory(target.dir, nestedDir);
    const variant = runFallowDeadCode({
      fallowBin,
      projectDir: nestedDir,
      threads: 1,
      noCache: true,
      clockEpoch: options.clockEpoch,
    });
    if (!variant.ok) {
      return {
        status: "fail",
        only_reference: [],
        only_variant: [],
        reason: `root variant failed: ${variant.error}`,
      };
    }
    return formatDiffOutcome(compareNormalizedJson(isolatedReferenceReport, variant.report));
  } finally {
    rmSync(tempBase, { recursive: true, force: true });
  }
};

export const stripFindingIdSuffix = (findingId) => findingId.replace(/~\d+$/, "");

const formatSingleLocation = (loc) => {
  if (!loc || typeof loc !== "object") {
    return "none";
  }
  const path = typeof loc.path === "string" ? loc.path : "";
  const line = typeof loc.line === "number" ? String(loc.line) : "none";
  return path ? `${path}:${line}` : line;
};

const findingLocationDescriptor = (finding) => {
  const primary = formatSingleLocation(finding?.location);
  const locations = finding?.details?.locations;
  if (Array.isArray(locations) && locations.length > 0) {
    const all = locations.map(formatSingleLocation).toSorted();
    return `${primary}|locations:[${all.join(",")}]`;
  }
  return primary;
};

export const compareFindingIdsAndLines = (referenceReport, variantReport) => {
  const refError = validateDeadCodeReport(referenceReport);
  if (refError) {
    return {
      equal: false,
      only_reference: [],
      only_variant: [],
      reason: `invalid reference report: ${refError}`,
    };
  }
  const varError = validateDeadCodeReport(variantReport);
  if (varError) {
    return {
      equal: false,
      only_reference: [],
      only_variant: [],
      reason: `invalid variant report: ${varError}`,
    };
  }
  const toKey = (finding) =>
    `${stripFindingIdSuffix(finding.finding_id)}@${findingLocationDescriptor(finding)}`;
  const refKeys = referenceReport.findings.map(toKey);
  const varKeys = variantReport.findings.map(toKey);
  const diff = multisetDiff(refKeys, varKeys);
  return {
    equal: diff.onlyReference.length === 0 && diff.onlyVariant.length === 0,
    only_reference: diff.onlyReference,
    only_variant: diff.onlyVariant,
  };
};

export const isBinaryFile = (filePath, buffer) => {
  if (BINARY_EXTENSIONS.has(extname(filePath).toLowerCase())) {
    return true;
  }
  const probeLength = Math.min(buffer.length, BINARY_PROBE_BYTES);
  for (let index = 0; index < probeLength; index += 1) {
    if (buffer[index] === 0) {
      return true;
    }
  }
  try {
    UTF8_DECODER.decode(buffer);
    return false;
  } catch {
    return true;
  }
};

const walkTransformableFiles = (dir) => {
  const files = [];
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const fullPath = join(dir, entry.name);
    if (entry.isDirectory()) {
      if (!SKIPPED_TRANSFORM_DIRS.has(entry.name)) {
        files.push(...walkTransformableFiles(fullPath));
      }
    } else if (entry.isFile()) {
      files.push(fullPath);
    }
  }
  return files;
};

export const convertTreeToCrlf = (rootDir) => {
  for (const filePath of walkTransformableFiles(rootDir)) {
    const buffer = readFileSync(filePath);
    if (isBinaryFile(filePath, buffer)) {
      continue;
    }
    const text = UTF8_DECODER.decode(buffer);
    const crlf = text.replace(/\r\n/g, "\n").replace(/\r/g, "\n").replace(/\n/g, "\r\n");
    writeFileSync(filePath, crlf, "utf8");
  }
};

const hasUtf8Bom = (buffer) =>
  buffer.length >= 3 && buffer[0] === 0xef && buffer[1] === 0xbb && buffer[2] === 0xbf;

export const prependBomToTree = (rootDir) => {
  for (const filePath of walkTransformableFiles(rootDir)) {
    const buffer = readFileSync(filePath);
    if (isBinaryFile(filePath, buffer) || hasUtf8Bom(buffer)) {
      continue;
    }
    writeFileSync(filePath, Buffer.concat([UTF8_BOM_BYTES, buffer]));
  }
};

const runTextCopyVariant = ({
  fallowBin,
  target,
  isolatedReferenceReport,
  options,
  label,
  transformTree,
}) => {
  const tempBase = mkdtempSync(join(tmpdir(), `fallow-invariance-${label}-`));
  try {
    assertCleanTempAncestry(tempBase);
    const copyDir = join(tempBase, "project");
    copyProjectDirectory(target.dir, copyDir);
    transformTree(copyDir);
    const variant = runFallowDeadCode({
      fallowBin,
      projectDir: copyDir,
      threads: 1,
      noCache: true,
      clockEpoch: options.clockEpoch,
    });
    if (!variant.ok) {
      return {
        status: "fail",
        only_reference: [],
        only_variant: [],
        reason: `${label} variant failed: ${variant.error}`,
      };
    }
    return formatDiffOutcome(compareFindingIdsAndLines(isolatedReferenceReport, variant.report));
  } finally {
    rmSync(tempBase, { recursive: true, force: true });
  }
};

const runCrlfVariant = (context) =>
  runTextCopyVariant({
    ...context,
    label: "crlf",
    transformTree: convertTreeToCrlf,
  });

const runBomVariant = (context) =>
  runTextCopyVariant({
    ...context,
    label: "bom",
    transformTree: prependBomToTree,
  });

const TRANSFORMATION_RUNNERS = {
  threads: runThreadsVariant,
  cache: runCacheVariant,
  root: runRootVariant,
  crlf: runCrlfVariant,
  bom: runBomVariant,
};

const ISOLATED_TRANSFORMATIONS = new Set(["root", "crlf", "bom"]);

const runIsolatedBaseline = ({ fallowBin, target, options }) => {
  const tempBase = mkdtempSync(join(tmpdir(), "fallow-invariance-baseline-"));
  try {
    assertCleanTempAncestry(tempBase);
    const baselineDir = join(tempBase, "project");
    copyProjectDirectory(target.dir, baselineDir);
    return runFallowDeadCode({
      fallowBin,
      projectDir: baselineDir,
      threads: 1,
      noCache: true,
      clockEpoch: options.clockEpoch,
    });
  } finally {
    rmSync(tempBase, { recursive: true, force: true });
  }
};

export const runInvarianceSuite = (options) => {
  if (options.targets.length === 0) {
    throw new Error("Provide at least one project with --project-dir PATH or --project id=PATH");
  }
  for (const target of options.targets) {
    if (!existsSync(target.dir) || !statSync(target.dir).isDirectory()) {
      throw new Error(`Project directory not found: ${target.dir}`);
    }
  }

  const fallowBin = defaultFallowBin(options.fallowBin);
  const exceptions = loadExceptions(options.exceptions);
  const entries = [];

  for (const target of options.targets) {
    const activeTransformations = [];
    for (const transformation of options.transformations) {
      const exception = findException(exceptions, target.id, transformation);
      if (exception) {
        entries.push({
          project: target.id,
          transformation,
          status: "skipped",
          only_reference: [],
          only_variant: [],
          reason: exception.reason,
        });
      } else {
        activeTransformations.push(transformation);
      }
    }

    if (activeTransformations.length === 0) {
      continue;
    }

    const reference = runFallowDeadCode({
      fallowBin,
      projectDir: target.dir,
      threads: 1,
      noCache: true,
      clockEpoch: options.clockEpoch,
    });

    if (!reference.ok) {
      for (const transformation of activeTransformations) {
        entries.push({
          project: target.id,
          transformation,
          status: "fail",
          only_reference: [],
          only_variant: [],
          reason: `reference run failed: ${reference.error}`,
        });
      }
      continue;
    }

    const needsIsolatedBaseline =
      activeTransformations.some((name) => ISOLATED_TRANSFORMATIONS.has(name)) &&
      hasInheritedAncestorConfig(target.dir);
    let isolatedBaseline = reference;
    if (needsIsolatedBaseline) {
      try {
        isolatedBaseline = runIsolatedBaseline({ fallowBin, target, options });
      } catch (error) {
        isolatedBaseline = {
          ok: false,
          error: error instanceof Error ? error.message : String(error),
        };
      }
    }

    for (const transformation of activeTransformations) {
      if (ISOLATED_TRANSFORMATIONS.has(transformation) && !isolatedBaseline.ok) {
        entries.push({
          project: target.id,
          transformation,
          status: "fail",
          only_reference: [],
          only_variant: [],
          reason: `isolated reference run failed: ${isolatedBaseline.error}`,
        });
        continue;
      }

      const runner = TRANSFORMATION_RUNNERS[transformation];
      let outcome;
      try {
        outcome = runner({
          fallowBin,
          target,
          referenceReport: reference.report,
          isolatedReferenceReport: isolatedBaseline.report,
          options,
        });
      } catch (error) {
        outcome = {
          status: "fail",
          only_reference: [],
          only_variant: [],
          reason: `${transformation} variant threw: ${error instanceof Error ? error.message : String(error)}`,
        };
      }
      entries.push({
        project: target.id,
        transformation,
        ...outcome,
      });
    }
  }

  const summary = {
    total: entries.length,
    pass: entries.filter((entry) => entry.status === "pass").length,
    fail: entries.filter((entry) => entry.status === "fail").length,
    skipped: entries.filter((entry) => entry.status === "skipped").length,
  };

  return {
    schema_version: 1,
    transformations: options.transformations,
    entries,
    summary,
  };
};

export const main = (argv = process.argv.slice(2)) => {
  const options = parseArgs(argv);
  const report = runInvarianceSuite(options);
  const reportPath = resolve(options.report);
  mkdirSync(dirname(reportPath), { recursive: true });
  writeFileSync(reportPath, `${JSON.stringify(report, null, 2)}\n`, "utf8");

  for (const entry of report.entries) {
    const detail = entry.reason ? ` (${entry.reason})` : "";
    console.log(`[${entry.status}] ${entry.project} :: ${entry.transformation}${detail}`);
  }
  return report.summary.fail === 0 ? 0 : 1;
};

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  runCliMain(() => main(process.argv.slice(2)));
}
