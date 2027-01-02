import { once } from "node:events";
import path from "node:path";

import {
  CALL_EVIDENCE_OPERATION,
  MUTANT_TYPECHECK_OPERATION,
  SESSION_ENVELOPE_TYPES,
  STATUS_OPERATION,
  WIRE_PROTOCOL_VERSION,
} from "./generated-protocol.mjs";
import { analyzeSemanticQueries, createSemanticSession } from "./semantic.mjs";
import { checkMutants } from "./mutant-typecheck.mjs";
import { collectCallEvidence } from "./call-evidence.mjs";
import {
  createCallEvidenceResponse,
  createMutantTypecheckResponse,
  createSemanticResponse,
  createStatusResponse,
  parseRequest,
} from "./protocol.mjs";

const MAX_REQUEST_BYTES = 8 * 1024 * 1024;
const [ANALYZE_ENVELOPE, SHUTDOWN_ENVELOPE] = SESSION_ENVELOPE_TYPES;
const STATUS_FIELDS = [
  ["protocol_version", WIRE_PROTOCOL_VERSION],
  ["operation", STATUS_OPERATION],
];

export const readAll = async (input, maximumBytes = MAX_REQUEST_BYTES) => {
  const chunks = [];
  let byteLength = 0;
  for await (const chunk of input) {
    const buffer = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk);
    byteLength += buffer.byteLength;
    if (byteLength > maximumBytes) {
      throw new Error(`stdin exceeded the ${maximumBytes} byte request limit`);
    }
    chunks.push(buffer);
  }
  return Buffer.concat(chunks).toString("utf8");
};

const LINE_FEED = 0x0a;

/**
 * Yield each line of `input` without its line feed. The limit applies to the
 * bytes read so far, so a line that never ends fails at the limit and not at
 * the end of the input.
 */
export const readBoundedLines = async function* (input, maximumBytes = MAX_REQUEST_BYTES) {
  let parts = [];
  let byteLength = 0;
  const append = (part) => {
    byteLength += part.byteLength;
    if (byteLength > maximumBytes) {
      throw new Error(`session request exceeded the ${maximumBytes} byte limit`);
    }
    parts.push(part);
  };
  const takeLine = () => {
    const line = Buffer.concat(parts).toString("utf8");
    parts = [];
    byteLength = 0;
    return line;
  };
  for await (const chunk of input) {
    const buffer = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk);
    let start = 0;
    for (let end = buffer.indexOf(LINE_FEED); end !== -1; end = buffer.indexOf(LINE_FEED, start)) {
      append(buffer.subarray(start, end));
      yield takeLine();
      start = end + 1;
    }
    append(buffer.subarray(start));
  }
  if (byteLength > 0) yield takeLine();
};

/** Write one JSON line, and wait until `output` accepts more data. */
const writeJson = async (output, value) => {
  if (!output.write(`${JSON.stringify(value)}\n`)) await once(output, "drain");
};

const sessionFileChanges = (value, root) => {
  if (value === undefined) return undefined;
  if (value?.invalidate_all === true && Object.keys(value).length === 1) {
    return { invalidateAll: true };
  }
  const allowed = new Set(["changed", "created", "deleted"]);
  if (
    typeof value !== "object" ||
    value === null ||
    Array.isArray(value) ||
    Object.keys(value).some((key) => !allowed.has(key))
  ) {
    throw new Error("session file_changes contains an unsupported field");
  }
  const resolveFiles = (files, field) => {
    if (files === undefined) return undefined;
    if (!Array.isArray(files)) throw new Error(`session file_changes.${field} must be an array`);
    return files.map((file) => {
      if (typeof file !== "string" || file.length === 0 || path.isAbsolute(file)) {
        throw new Error(`session file_changes.${field} must contain project-relative paths`);
      }
      const resolved = path.resolve(root, file);
      const relative = path.relative(root, resolved);
      if (relative === ".." || relative.startsWith(`..${path.sep}`)) {
        throw new Error(`session file_changes.${field} must stay within the session root`);
      }
      return resolved;
    });
  };
  return {
    ...(value.changed ? { changed: resolveFiles(value.changed, "changed") } : {}),
    ...(value.created ? { created: resolveFiles(value.created, "created") } : {}),
    ...(value.deleted ? { deleted: resolveFiles(value.deleted, "deleted") } : {}),
  };
};

const runSession = async (input, output) => {
  let session;
  let root;
  try {
    for await (const line of readBoundedLines(input)) {
      if (line.trim() === "") continue;
      const envelope = parseJsonRequest(line);
      if (envelope?.type === SHUTDOWN_ENVELOPE) return;
      if (
        envelope?.type !== ANALYZE_ENVELOPE ||
        !Number.isSafeInteger(envelope.request_id) ||
        envelope.request_id < 0 ||
        !Number.isSafeInteger(envelope.revision) ||
        envelope.revision < 1
      ) {
        throw new Error("invalid semantic session envelope");
      }
      const request = parseRequest(envelope.request);
      if (
        request.operation === MUTANT_TYPECHECK_OPERATION ||
        request.operation === CALL_EVIDENCE_OPERATION
      ) {
        throw new Error(`a semantic session does not accept a ${request.operation} request`);
      }
      if (!session) {
        root = request.root;
        session = createSemanticSession(root);
      }
      if (request.root !== root) throw new Error("semantic session root mismatch");
      const startedAt = performance.now();
      const result = session.analyze(request, {
        revision: envelope.revision,
        fileChanges: sessionFileChanges(envelope.file_changes, root),
      });
      await writeJson(output, {
        request_id: envelope.request_id,
        revision: envelope.revision,
        response: responseFor(result, performance.now() - startedAt),
      });
    }
  } finally {
    session?.close();
  }
};

const parseJsonRequest = (source) => {
  try {
    return JSON.parse(source);
  } catch {
    throw new Error("stdin must contain one valid JSON request");
  }
};

const isStatusRequest = (request) =>
  Object.keys(request ?? {}).length === STATUS_FIELDS.length &&
  STATUS_FIELDS.every(([name, value]) => request[name] === value);

const responseFor = (result, elapsedMs) => createSemanticResponse({ ...result, elapsedMs });

export const run = async ({ input, output, args = [] }) => {
  if (args.length > 0) {
    if (args.length === 1 && args[0] === "--session") {
      await runSession(input, output);
      return;
    }
    if (args.length === 1 && args[0] === "--status") {
      await writeJson(output, createStatusResponse());
      return;
    }
    throw new Error(`unknown argument: ${args[0]}`);
  }
  const startedAt = performance.now();
  const rawRequest = parseJsonRequest(await readAll(input));
  if (isStatusRequest(rawRequest)) {
    await writeJson(output, createStatusResponse());
    return;
  }
  const request = parseRequest(rawRequest);
  if (request.operation === MUTANT_TYPECHECK_OPERATION) {
    const results = checkMutants(request);
    await writeJson(
      output,
      createMutantTypecheckResponse({ results, elapsedMs: performance.now() - startedAt }),
    );
    return;
  }
  if (request.operation === CALL_EVIDENCE_OPERATION) {
    const evidence = collectCallEvidence(request);
    await writeJson(
      output,
      createCallEvidenceResponse({ ...evidence, elapsedMs: performance.now() - startedAt }),
    );
    return;
  }
  const result = analyzeSemanticQueries(request);
  await writeJson(output, responseFor(result, performance.now() - startedAt));
};
