// Generated from tools/mutation-runner/src/runtime/child.mjs. Do not edit.
import { appendFileSync, mkdirSync, readFileSync, realpathSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";

/**
 * The environment of a test process that a child-process adapter starts.
 * The preload reads each value and removes it, so the test code never sees
 * it.
 */
export const CHILD_ENV = Object.freeze({
  /** The path of the overlay file: `{ "<real source path>": { source, path, target } }`. */
  overlay: "FALLOW_MUTATION_OVERLAY",
  /** The id of the active mutant. Absent in a dry run. */
  active: "FALLOW_MUTATION_ACTIVE",
  /** The path of the file that receives one JSON line for each finished test. */
  hits: "FALLOW_MUTATION_HITS",
  /** `1` in a dry run that records the arguments of the wrapped exports. */
  record: "FALLOW_MUTATION_RECORD",
});

/** The prefix of the test diagnostic that carries the hits of a test. */
export const HITS_DIAGNOSTIC = "fallow-mutation-hits:";

/** The private integrity log shared by a test process and its Node children. */
export const overlayErrorsPath = (overlayPath) => `${overlayPath}.errors`;

/** The reach probes from file cleanup after the last test report. */
export const tailProbesPath = (overlayPath) => `${overlayPath}.probes`;

/** The child hits of a test file outside its tests: `{ hits, loaded, lost }`. */
export const fileChildHitsPath = (overlayPath) => `${overlayPath}.children`;

/** The private directory where each Node child of a test writes its hits. */
export const childHitsPath = (overlayPath) => `${overlayPath}.hits`;

/**
 * The private directory where a Bun test process and each of its Bun children
 * write the child token of their process id (see `bun-subprocess-preload.mjs`).
 */
export const childTokensPath = (overlayPath) => `${overlayPath}.tokens`;

/** Writes the child token of the process `pid`. */
export const writeChildToken = (overlayPath, pid, token) => {
  const dir = childTokensPath(overlayPath);
  mkdirSync(dir, { recursive: true });
  writeFileSync(join(dir, String(pid)), token);
};

/** Reads the child token of the process `pid`, or null without one. */
export const readChildToken = (overlayPath, pid) => {
  try {
    return readFileSync(join(childTokensPath(overlayPath), String(pid)), "utf8");
  } catch {
    return null;
  }
};

/** Records incomplete instrumentation even when a test ignores its child's result. */
export const recordOverlayError = (overlayPath, message) => {
  appendFileSync(overlayErrorsPath(overlayPath), `${message}\n`);
};

/** Reads one variable of the child environment and removes it. */
export const takeChildEnv = (name) => {
  const value = process.env[name];
  delete process.env[name];
  return typeof value === "string" && value.length > 0 ? value : null;
};

export const realPath = (path) => {
  try {
    return realpathSync(path);
  } catch {
    return resolve(path);
  }
};

/**
 * Reads the overlay file as a map from the real path of a source file to
 * `{ source, path, target }`. No file gives an empty map.
 */
export const readOverlay = (path) =>
  path === null ? new Map() : new Map(Object.entries(JSON.parse(readFileSync(path, "utf8"))));

/** Escapes the regular expression characters of a text. */
export const escapeRegExp = (text) => text.replace(/[.*+?^${}()|[\]\\]/gu, "\\$&");
