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

const writeJson = (output, value) => {
  output.write(`${JSON.stringify(value)}\n`);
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

const withoutCarriageReturn = (line) => (line.endsWith("\r") ? line.slice(0, -1) : line);

/**
 * Gives each line of `input` without its line break, LF or CRLF.
 * `node:readline` also splits at U+2028 and U+2029, which are legal in a JSON
 * string such as a file path.
 */
const readLines = async function* (input) {
  let rest = "";
  input.setEncoding("utf8");
  for await (const chunk of input) {
    const lines = chunk.split("\n");
    lines[0] = rest + lines[0];
    rest = lines.pop();
    yield* lines.map(withoutCarriageReturn);
  }
  if (rest.length > 0) yield withoutCarriageReturn(rest);
};

const runSession = async (input, output) => {
  let session;
  let root;
  try {
    for await (const line of readLines(input)) {
      if (Buffer.byteLength(line, "utf8") > MAX_REQUEST_BYTES) {
        throw new Error(`session request exceeded the ${MAX_REQUEST_BYTES} byte limit`);
      }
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
      writeJson(output, {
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
      writeJson(output, createStatusResponse());
      return;
    }
    throw new Error(`unknown argument: ${args[0]}`);
  }
  const startedAt = performance.now();
  const rawRequest = parseJsonRequest(await readAll(input));
  if (isStatusRequest(rawRequest)) {
    writeJson(output, createStatusResponse());
    return;
  }
  const request = parseRequest(rawRequest);
  if (request.operation === MUTANT_TYPECHECK_OPERATION) {
    const results = checkMutants(request);
    writeJson(
      output,
      createMutantTypecheckResponse({ results, elapsedMs: performance.now() - startedAt }),
    );
    return;
  }
  if (request.operation === CALL_EVIDENCE_OPERATION) {
    const evidence = collectCallEvidence(request);
    writeJson(
      output,
      createCallEvidenceResponse({ ...evidence, elapsedMs: performance.now() - startedAt }),
    );
    return;
  }
  const result = analyzeSemanticQueries(request);
  writeJson(output, responseFor(result, performance.now() - startedAt));
};
