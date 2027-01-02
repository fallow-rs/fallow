// Type-checks mutated source files for `fallow mutation --typecheck`.
//
// The check applies one mutant at a time to an in-memory copy of its file and
// compares the error diagnostics of that file with the diagnostics of the
// original file. A new error makes the mutant `compile-error`. The check reads
// only the mutated file, so a mutant that breaks only another file stays
// `compiles`. The project files on disk never change.

import { createHash } from "node:crypto";
import path from "node:path";

import {
  READ_FROM_DISK,
  createApi as createBackendApi,
  isInferredProject,
  projectCompilerOptions,
  sync,
} from "./backend.mjs";

import { canonicalFileIdentity } from "./file-identity.mjs";
import { NON_NULLISH_HINT, nonNullishMutants } from "./optional-chain-proof.mjs";
import { createRootConfinementCheck, MAX_CHECKER_READ_BYTES } from "./read-scope.mjs";
import { readRegularFile } from "./regular-file.mjs";

const { DiagnosticCategory } = sync;

const JAVASCRIPT_EXTENSIONS = new Set([".js", ".jsx", ".mjs", ".cjs"]);
const LEADING_COMMENTS = /^(?:\s|\/\/[^\n]*|\/\*[\s\S]*?\*\/)*/u;
const NO_CHECK_PRAGMA = /@ts-nocheck\b/u;
const MAX_CODES = 8;

const sha256 = (bytes) => createHash("sha256").update(bytes).digest("hex");

const hasNoCheckPragma = (text) => NO_CHECK_PRAGMA.test(LEADING_COMMENTS.exec(text)?.[0] ?? "");

const isChecked = (project, absolutePath, text) => {
  if (hasNoCheckPragma(text)) return false;
  if (!JAVASCRIPT_EXTENSIONS.has(path.extname(absolutePath).toLowerCase())) return true;
  return projectCompilerOptions(project).checkJs === true;
};

const errorKey = (diagnostic) => `${diagnostic.code}\u0000${diagnostic.text}`;

const fileErrors = (project, absolutePath) =>
  [
    ...project.program.getSyntacticDiagnostics(absolutePath),
    ...project.program.getSemanticDiagnostics(absolutePath),
  ].filter((diagnostic) => diagnostic.category === DiagnosticCategory.Error);

const countKeys = (diagnostics) => {
  const counts = new Map();
  for (const diagnostic of diagnostics) {
    const key = errorKey(diagnostic);
    counts.set(key, (counts.get(key) ?? 0) + 1);
  }
  return counts;
};

// The codes of the errors that the mutated file has and the original file
// does not have. Positions move with the mutation, so the comparison uses the
// code and the message text.
const newErrorCodes = (baseline, diagnostics) => {
  const remaining = new Map(baseline);
  const codes = new Set();
  for (const diagnostic of diagnostics) {
    const key = errorKey(diagnostic);
    const count = remaining.get(key) ?? 0;
    if (count > 0) remaining.set(key, count - 1);
    else codes.add(diagnostic.code);
  }
  return [...codes].toSorted((left, right) => left - right).slice(0, MAX_CODES);
};

const hasUtf8Bom = (bytes) =>
  bytes.length >= 3 && bytes[0] === 0xef && bytes[1] === 0xbb && bytes[2] === 0xbf;

const withoutUtf8Bom = (bytes) => (hasUtf8Bom(bytes) ? bytes.subarray(3) : bytes);

// Spans count bytes after a leading UTF-8 BOM, matching the mutation planner,
// while `source_sha256` hashes the raw file bytes.
const mutatedText = (original, mutant) => {
  const bom = hasUtf8Bom(original) ? 3 : 0;
  const body = bom === 0 ? original : original.subarray(bom);
  return Buffer.concat([
    original.subarray(0, bom),
    body.subarray(0, mutant.start),
    Buffer.from(mutant.replacement, "utf8"),
    body.subarray(mutant.end),
  ]).toString("utf8");
};

const unchecked = (file, reason) =>
  file.mutants.map((mutant) => ({ id: mutant.id, outcome: "unchecked", reason }));

const readOriginal = ({ isWithinRoot }, file) => {
  if (!isWithinRoot(file.absolutePath)) return null;
  try {
    return readRegularFile(file.absolutePath, undefined, MAX_CHECKER_READ_BYTES);
  } catch {
    return null;
  }
};

const defaultProjectConfig = (api, absolutePath) => {
  const snapshot = api.updateSnapshot({ openFiles: [absolutePath] });
  try {
    const project = snapshot.getDefaultProjectForFile(absolutePath);
    return project && !isInferredProject(project) ? project.configFileName : null;
  } finally {
    try {
      api.updateSnapshot({ closeFiles: [absolutePath] }).dispose();
    } finally {
      snapshot.dispose();
    }
  }
};

const createOverlayApi = (root, createApi) => {
  const overlay = new Map();
  const api = createApi({
    cwd: root,
    fs: {
      readFile: (fileName) =>
        (overlay.size === 0 ? undefined : overlay.get(canonicalFileIdentity(fileName))) ??
        READ_FROM_DISK,
    },
  });
  return { api, overlay };
};

const sourceSkipReason = (file, original) => {
  if (original === null) return "file-missing";
  const changed = file.sourceSha256 !== null && sha256(original) !== file.sourceSha256;
  return changed ? "source-changed" : null;
};

const projectSkipReason = (project, file, original) => {
  if (!project?.program.getSourceFile(file.absolutePath)) return "no-project";
  return isChecked(project, file.absolutePath, original.toString("utf8"))
    ? null
    : "not-type-checked";
};

const checkMutant = (context, check, mutant) => {
  context.overlay.set(check.identity, mutatedText(check.original, mutant));
  const next = context.api.updateSnapshot(check.changes);
  check.snapshot.dispose();
  check.snapshot = next;
  const project = next.getProject(check.config);
  if (!project) return { id: mutant.id, outcome: "unchecked", reason: "no-project" };
  const errors = fileErrors(project, check.file.absolutePath);
  const codes = newErrorCodes(check.baseline, errors);
  if (codes.length > 0) return { id: mutant.id, outcome: "compile-error", codes };
  return check.hinted.has(mutant.id)
    ? { id: mutant.id, outcome: "compiles", hint: NON_NULLISH_HINT }
    : { id: mutant.id, outcome: "compiles" };
};

const checkInProject = (context, file, original, config) => {
  const check = {
    file,
    original,
    config,
    identity: canonicalFileIdentity(file.absolutePath),
    changes: { fileChanges: { changed: [file.absolutePath] } },
    snapshot: context.api.updateSnapshot({ openProjects: [config] }),
    baseline: null,
    hinted: new Set(),
  };
  try {
    const project = check.snapshot.getProject(config);
    const reason = projectSkipReason(project, file, original);
    if (reason !== null) return unchecked(file, reason);
    check.baseline = countKeys(fileErrors(project, file.absolutePath));
    check.hinted = nonNullishMutants(project, file, withoutUtf8Bom(original));
    return file.mutants.map((mutant) => checkMutant(context, check, mutant));
  } finally {
    context.overlay.delete(check.identity);
    try {
      context.api.updateSnapshot({ ...check.changes, closeProjects: [config] }).dispose();
    } finally {
      check.snapshot.dispose();
    }
  }
};

const checkFile = (context, file) => {
  const original = readOriginal(context, file);
  const reason = sourceSkipReason(file, original);
  if (reason !== null) return unchecked(file, reason);
  const config = defaultProjectConfig(context.api, file.absolutePath);
  if (config === null) return unchecked(file, "no-project");
  return checkInProject(context, file, original, config);
};

/** Type-checks each mutant of a parsed `mutant-typecheck` request. */
export const checkMutants = ({ root, files }, { createApi = createBackendApi } = {}) => {
  if (files.length === 0) return [];
  const context = {
    ...createOverlayApi(root, createApi),
    isWithinRoot: createRootConfinementCheck(root),
  };
  try {
    return files.flatMap((file) => checkFile(context, file));
  } finally {
    context.api.close();
  }
};
