import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { once } from "node:events";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { Writable } from "node:stream";
import test from "node:test";
import { fileURLToPath } from "node:url";

import { createApi } from "../src/backend.mjs";
import { readBoundedLines, run } from "../src/cli.mjs";
import { ANALYSIS_OPERATION, WIRE_PROTOCOL_VERSION } from "../src/generated-protocol.mjs";
import { createSemanticSession } from "../src/semantic.mjs";

const sidecarRoot = path.dirname(path.dirname(fileURLToPath(import.meta.url)));
const executable = process.env.FALLOW_TYPE_AWARE_BIN
  ? path.resolve(process.env.FALLOW_TYPE_AWARE_BIN)
  : path.join(sidecarRoot, "fallow-type-aware.mjs");

const linesOf = async (chunks, limit) => {
  const lines = [];
  for await (const line of readBoundedLines(chunks, limit)) lines.push(line);
  return lines;
};

test("session lines split at line feeds, also inside a character and without a last one", async () => {
  const bytes = Buffer.from('{"a":"\u00e9"}\n\nlast', "utf8");
  const single = [...bytes].map((byte) => Buffer.from([byte]));
  assert.deepEqual(await linesOf([bytes]), ['{"a":"\u00e9"}', "", "last"]);
  assert.deepEqual(await linesOf(single), ['{"a":"\u00e9"}', "", "last"]);
  assert.deepEqual(await linesOf(["1234\n1234\n"], 4), ["1234", "1234"]);
});

test("a session line without an end stops at the limit", async () => {
  let chunksRead = 0;
  const endless = (function* () {
    for (;;) {
      chunksRead += 1;
      yield Buffer.alloc(4, 0x61);
    }
  })();
  await assert.rejects(linesOf(endless, 10), /session request exceeded the 10 byte limit/u);
  assert.equal(chunksRead, 3);
});

test("a session ignores a blank line", () => {
  const result = spawnSync(process.execPath, [executable, "--session"], {
    input: '\n  \r\n{"type":"shutdown"}\n',
    encoding: "utf8",
  });
  assert.equal(result.stderr, "");
  assert.equal(result.status, 0);
});

test("the companion waits for a slow reader before it returns", async () => {
  const pending = [];
  const output = new Writable({
    highWaterMark: 1,
    write: (_chunk, _encoding, done) => pending.push(done),
  });
  let isDone = false;
  const finished = run({ input: [], output, args: ["--status"] }).then(() => {
    isDone = true;
    return undefined;
  });
  await new Promise(setImmediate);
  assert.equal(pending.length, 1);
  assert.equal(isDone, false);
  pending[0]();
  await finished;
});

test("a reader that closes the pipe ends the companion without an error", async () => {
  const child = spawn(process.execPath, [executable, "--session"]);
  try {
    let stderr = "";
    child.stderr.setEncoding("utf8").on("data", (text) => {
      stderr += text;
    });
    // The companion can exit before it reads each request.
    child.stdin.on("error", () => {});
    child.stdout.destroy();
    const request = {
      protocol_version: WIRE_PROTOCOL_VERSION,
      operation: ANALYSIS_OPERATION,
      root: sidecarRoot,
      projects: [],
      queries: [],
    };
    for (const revision of [1, 2, 3]) {
      const envelope = { type: "analyze", request_id: revision, revision, request };
      child.stdin.write(`${JSON.stringify(envelope)}\n`);
    }
    const [code] = await once(child, "close");
    assert.equal(stderr, "");
    assert.equal(code, 0);
  } finally {
    child.kill();
  }
});

test("a session starts a new checker after an update fails", () => {
  const root = mkdtempSync(path.join(tmpdir(), "fallow-session-failure-"));
  const write = (name, text) => {
    mkdirSync(path.dirname(path.join(root, name)), { recursive: true });
    writeFileSync(path.join(root, name), text);
  };
  write("a/tsconfig.json", '{"files":["a.ts"]}');
  write("a/a.ts", "export const a = 1;\n");
  write("tsconfig.json", '{"files":[],"references":[{"path":"./a"}]}');
  const snapshots = [];
  let created = 0;
  let updates = 0;
  const session = createSemanticSession(root, {
    createApi: (cwd) => {
      created += 1;
      const api = createApi({ cwd });
      return {
        close: () => api.close(),
        updateSnapshot: (changes) => {
          updates += 1;
          // The explicit solution config needs more than one update.
          if (updates === 2) throw new Error("the checker stopped");
          const snapshot = api.updateSnapshot(changes);
          snapshots.push(snapshot);
          return snapshot;
        },
      };
    },
  });
  const request = {
    root,
    projects: [{ path: "tsconfig.json", absolutePath: path.join(root, "tsconfig.json") }],
    queries: [{ id: 1, operation: "type-coupling", entryPoints: [] }],
    evidenceLimit: 10,
  };
  try {
    assert.throws(() => session.analyze(request, { revision: 1 }), /the checker stopped/u);
    assert.deepEqual(
      snapshots.map((snapshot) => snapshot.isDisposed()),
      [true],
    );
    const result = session.analyze(request, {
      revision: 2,
      fileChanges: { changed: [path.join(root, "a", "a.ts")] },
    });
    assert.equal(created, 2);
    assert.deepEqual(result.selectedTsconfigs, ["a/tsconfig.json"]);
    assert.equal(result.projectResults[0].invalidation_kind, "full");
    assert.equal(result.projectResults[0].program_reused_from_previous_snapshot, false);
    session.analyze(request, { revision: 3 });
    assert.equal(created, 2, "a healthy session keeps its checker");
  } finally {
    session.close();
    rmSync(root, { recursive: true, force: true });
  }
});
