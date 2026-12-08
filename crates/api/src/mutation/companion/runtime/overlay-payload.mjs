// Generated from tools/mutation-runner/src/runtime/overlay-payload.mjs. Do not edit.
/**
 * The overlay in the form that Vitest gives to each test worker.
 *
 * Vitest sends the provided values to each worker for each test file, with
 * structured clone. A run with reach selection has an overlay entry for each
 * file that a test file reaches (thousands of entries), and a plain object
 * of that size costs the main process and each worker milliseconds per test
 * file. One string costs almost nothing to send. The worker decodes it only
 * when a native load can match an entry.
 *
 * The payload is the real path, the source and the target of each entry,
 * joined with NUL. A path cannot hold a NUL character.
 */

const SEPARATOR = "\0";
const FIELDS = 3;
const DEPENDENCY_DIR = "node_modules";

/**
 * Encodes the `[realPath, { source, target }]` pairs of `overlay`. An entry
 * with a NUL in a field names no file that a load can give, and it would
 * move the fields of each later entry, so it is left out.
 */
export const encodeOverlay = (overlay) => {
  const parts = [];
  for (const [path, { source, target }] of overlay) {
    const fields = [path, source, target];
    if (fields.some((field) => field.includes(SEPARATOR))) continue;
    parts.push(...fields);
  }
  return parts.join(SEPARATOR);
};

/** Gives the `[realPath, { source, target }]` pairs of a payload. */
export const decodeOverlay = (payload) => {
  const entries = new Map();
  if (typeof payload !== "string" || payload.length === 0) return entries;
  const parts = payload.split(SEPARATOR);
  for (let index = 0; index + FIELDS <= parts.length; index += FIELDS) {
    entries.set(parts[index], { source: parts[index + 1], target: parts[index + 2] });
  }
  return entries;
};

/**
 * Gives a function from a real path to its overlay entry, or undefined.
 *
 * Most native loads of a worker are dependency files. When no entry is a
 * dependency file, such a load gives undefined with no decode, so a worker
 * that loads only dependencies never decodes the payload.
 */
export const overlayLookup = (payload) => {
  if (typeof payload !== "string" || payload.length === 0) return () => undefined;
  const skipDependencies = !payload.includes(DEPENDENCY_DIR);
  let entries = null;
  return (path) => {
    if (skipDependencies && path.includes(DEPENDENCY_DIR)) return undefined;
    entries ??= decodeOverlay(payload);
    return entries.get(path);
  };
};
