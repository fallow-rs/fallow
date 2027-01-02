import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";

const SCRIPT = "scripts/pgo-train.sh";

const withWorkDir = (run) => {
  const dir = mkdtempSync(join(tmpdir(), "pgo-train-test-"));
  try {
    const bin = join(dir, "fallow-multicall");
    writeFileSync(bin, "#!/bin/sh\nexit 0\n");
    chmodSync(bin, 0o755);
    const fixtures = join(dir, "fixtures");
    mkdirSync(fixtures);
    run({ dir, bin, fixtures });
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
};

const train = (bin, fixtures, output) =>
  spawnSync("bash", [SCRIPT, bin, fixtures, output], { encoding: "utf8" });

test("training creates a missing output directory before it resolves the output path", () => {
  withWorkDir(({ dir, bin, fixtures }) => {
    const outputDir = join(dir, "pgo-profile");
    // The empty fixtures directory stops the script after the path checks.
    const result = train(bin, fixtures, join(outputDir, "fallow.profdata"));
    assert.equal(result.status, 1);
    assert.match(result.stderr, /fixture .* is missing/u);
    assert.ok(existsSync(outputDir), "the script must create the output directory");
  });
});

// A stand-in for the instrumented binary. It answers the CLI commands and the
// LSP and MCP sessions, and on exit it writes to LLVM_PROFILE_FILE. It replaces
// %p with one fixed ID, because Windows can give a new process the ID of an
// earlier process.
const FAKE_BIN = `#!/usr/bin/env node
const { appendFileSync, readFileSync } = require("node:fs");
const path = require("node:path");
const mode = process.argv[2];
const writeProfile = () => {
  if (process.env.FAKE_NO_PROFILE === mode) return;
  appendFileSync(process.env.LLVM_PROFILE_FILE.replace("%p", "4242"), "raw");
};
if (mode !== "lsp-server" && mode !== "mcp-server") {
  // The CLI exits 2 for a command that it does not have.
  if (!["dead-code", "duplication", "health"].includes(mode)) process.exit(2);
  process.stdout.write("{}\\n");
  writeProfile();
  process.exit(0);
}
const lsp = mode === "lsp-server";
const send = (message) => {
  const body = JSON.stringify({ jsonrpc: "2.0", ...message });
  process.stdout.write(lsp ? \`Content-Length: \${Buffer.byteLength(body)}\\r\\n\\r\\n\${body}\` : \`\${body}\\n\`);
};
const answer = (message) => {
  if (lsp && message.method === "initialize") {
    const configPath = message.params?.initializationOptions?.configPath;
    const config = JSON.parse(readFileSync(configPath, "utf8"));
    if (path.basename(config?.cache?.dir ?? "") !== "lsp-cache") {
      process.stderr.write(\`unexpected lsp-config cache.dir: \${JSON.stringify(config)}\\n\`);
      process.exit(9);
    }
  }
  if (message.method === "exit") {
    writeProfile();
    process.exit(0);
  }
  if (message.method === "textDocument/didOpen") {
    send({ method: "textDocument/publishDiagnostics", params: { uri: message.params.textDocument.uri, diagnostics: [] } });
  }
  if (message.id === undefined) return;
  const result = message.method === "tools/list" ? { tools: [{ name: "check" }] } : message.method === "textDocument/codeLens" ? [] : message.method === "shutdown" ? null : {};
  send({ id: message.id, result });
};
let buffer = Buffer.alloc(0);
process.stdin.on("data", (chunk) => {
  buffer = Buffer.concat([buffer, chunk]);
  for (;;) {
    if (lsp) {
      const headerEnd = buffer.indexOf("\\r\\n\\r\\n");
      if (headerEnd === -1) return;
      const length = Number(/Content-Length: (\\d+)/i.exec(buffer.subarray(0, headerEnd))[1]);
      if (buffer.length < headerEnd + 4 + length) return;
      answer(JSON.parse(buffer.subarray(headerEnd + 4, headerEnd + 4 + length)));
      buffer = buffer.subarray(headerEnd + 4 + length);
    } else {
      const lineEnd = buffer.indexOf("\\n");
      if (lineEnd === -1) return;
      const line = buffer.subarray(0, lineEnd).toString().trim();
      buffer = buffer.subarray(lineEnd + 1);
      if (line) answer(JSON.parse(line));
    }
  }
});
process.stdin.on("end", () => {
  writeProfile();
  process.exit(0);
});
`;

// A stand-in for llvm-profdata: `merge -o <out> <dir>` and `show <out>`.
const FAKE_PROFDATA = `#!/bin/sh
case "$1" in
  merge) echo merged >"$3" ;;
  show) echo "Total functions: 1" ;;
esac
`;

const withTrainingSetup = (run) => {
  withWorkDir(({ dir, fixtures }) => {
    const bin = join(dir, "fake-fallow");
    writeFileSync(bin, FAKE_BIN);
    chmodSync(bin, 0o755);
    const profdata = join(dir, "fake-llvm-profdata");
    writeFileSync(profdata, FAKE_PROFDATA);
    chmodSync(profdata, 0o755);
    for (const fixture of ["preact", "fastify", "zod", "vue-core", "svelte"]) {
      mkdirSync(join(fixtures, fixture, "src"), { recursive: true });
      writeFileSync(join(fixtures, fixture, "package.json"), "{}");
      writeFileSync(join(fixtures, fixture, "src", "index.js"), "");
    }
    const output = join(dir, "pgo-profile", "fallow.profdata");
    const trainWith = (env = {}) =>
      spawnSync("bash", [SCRIPT, bin, fixtures, output], {
        encoding: "utf8",
        env: { ...process.env, LLVM_PROFDATA: profdata, ...env },
      });
    run({ trainWith, output });
  });
};

test("training passes when a later run gets the process ID of an earlier run", () => {
  withTrainingSetup(({ trainWith, output }) => {
    const result = trainWith();
    assert.equal(result.status, 0, result.stderr);
    assert.match(result.stderr, /mcp-server session: exit 0/u);
    assert.ok(existsSync(output), "the script must write the merged profile");
  });
});

test("training stops when a CLI run writes no raw profile", () => {
  withTrainingSetup(({ trainWith }) => {
    const result = trainWith({ FAKE_NO_PROFILE: "duplication" });
    assert.equal(result.status, 1);
    assert.match(result.stderr, /preact duplication wrote no raw profile/u);
  });
});

test("training stops when a session writes no raw profile", () => {
  withTrainingSetup(({ trainWith }) => {
    const result = trainWith({ FAKE_NO_PROFILE: "mcp-server" });
    assert.equal(result.status, 1);
    assert.match(result.stderr, /mcp-server session wrote no raw profile/u);
  });
});

test("training writes valid escaped JSON for LSP config when TMPDIR contains quotes", () => {
  withTrainingSetup(({ trainWith }) => {
    const quotedTmp = mkdtempSync(join(tmpdir(), 'pgo-train-"quoted"-'));
    try {
      const result = trainWith({ TMPDIR: quotedTmp });
      assert.equal(result.status, 0, result.stderr);
    } finally {
      rmSync(quotedTmp, { recursive: true, force: true });
    }
  });
});

test("training stops when it cannot create the output directory", () => {
  withWorkDir(({ dir, bin, fixtures }) => {
    const file = join(dir, "not-a-directory");
    writeFileSync(file, "");
    const result = train(bin, fixtures, join(file, "fallow.profdata"));
    assert.equal(result.status, 1);
    assert.match(result.stderr, /cannot create the output directory/u);
  });
});
