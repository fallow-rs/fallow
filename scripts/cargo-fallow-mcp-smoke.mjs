#!/usr/bin/env node
// Send the Rust routes of the MCP server to a published cargo-fallow binary.
// `mutation` with `kind: inspect` has no call, because it needs an earlier run.
// The Rust tests use a stub that prints a report from the test, so they cannot
// find a published release whose reports the server refuses.

import { execFileSync, spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";

const REPOSITORY = dirname(dirname(fileURLToPath(import.meta.url)));
const TIMEOUT_MS = 120_000;
const CLOSE_MS = 5_000;

/** The published release. Change the version and the checksum together. */
const contract = join(REPOSITORY, "crates/mcp/tests/fixtures/cargo-fallow-contract.json");
const VERSION = JSON.parse(readFileSync(contract, "utf8")).min_cargo_fallow;
const TARGET = "x86_64-unknown-linux-musl";
const SHA256 = "edaee1e58271248a1bae5d226f4eb946fc958d880bdeadd7f71c3c3fc1759ebe";

/** Tool, arguments, and the `kind` of the cargo-fallow report. */
const ROUTES = [
  ["analyze", { kind: "dead-code" }, "check"],
  ["analyze", { kind: "duplication" }, "dupes"],
  ["analyze", { kind: "health" }, "complexity"],
  ["analyze", { kind: "architecture" }, "boundaries"],
  ["mutation", { kind: "plan", all: true }, "mutants"],
];

const PROJECT = {
  "Cargo.toml": '[package]\nname = "smoke"\nversion = "0.1.0"\nedition = "2021"\n',
  "Cargo.lock": 'version = 4\n\n[[package]]\nname = "smoke"\nversion = "0.1.0"\n',
  "src/lib.rs": "pub fn larger(a: i32, b: i32) -> i32 {\n    if a > b { a } else { b }\n}\n",
};

function writeProject(root) {
  mkdirSync(join(root, "src"), { recursive: true });
  for (const [file, text] of Object.entries(PROJECT)) writeFileSync(join(root, file), text);
  copyFileSync(join(REPOSITORY, "rust-toolchain.toml"), join(root, "rust-toolchain.toml"));
}

/** Download the pinned release into `folder` and return the path of its binary. */
function download(folder) {
  const name = `cargo-fallow-${VERSION}-${TARGET}`;
  const archive = join(folder, `${name}.tar.gz`);
  const url = `https://github.com/fallow-rs/cargo-fallow/releases/download/v${VERSION}/${name}.tar.gz`;
  const limits = [
    "--proto",
    "=https",
    "--retry",
    "3",
    "--connect-timeout",
    "10",
    "--max-time",
    "30",
  ];
  const options = { stdio: "inherit", timeout: TIMEOUT_MS };
  execFileSync("curl", ["-fsSL", ...limits, "-o", archive, url], options);
  const actual = createHash("sha256").update(readFileSync(archive)).digest("hex");
  if (actual !== SHA256) throw new Error(`${name} has the checksum ${actual}, not ${SHA256}`);
  execFileSync("tar", ["-xzf", archive, "-C", folder], options);
  return join(folder, name, "cargo-fallow");
}

/** A client of one MCP server on stdio. */
function connect(server, cargoFallow, root) {
  const child = spawn(server, [], {
    cwd: root,
    env: { ...process.env, CARGO_FALLOW_BIN: cargoFallow, FALLOW_TELEMETRY: "0" },
    stdio: ["pipe", "pipe", "inherit"],
  });
  const waiting = new Map();
  let fail;
  const failed = new Promise((_, reject) => {
    fail = (reason) => reject(new Error(reason));
  });
  failed.catch(() => {});
  const timer = setTimeout(() => fail(`no answer after ${TIMEOUT_MS / 1000} seconds`), TIMEOUT_MS);
  const stopped = new Promise((done) => {
    child.on("exit", done);
    child.on("error", done);
  });
  child.on("error", (error) => fail(error.message));
  child.on("exit", (code, signal) => fail(`the server ended with ${signal ?? `code ${code}`}`));
  child.stdin.on("error", (error) => fail(`the server does not read: ${error.message}`));
  const lines = createInterface({ input: child.stdout });
  // The output of a server that ends can close before the event with its code.
  lines.on("close", () => {
    setTimeout(() => fail("the server closed its output"), 1_000).unref();
  });
  lines.on("line", (line) => {
    try {
      const message = JSON.parse(line);
      if (message.jsonrpc !== "2.0") throw new Error("not a message");
      waiting.get(message.id)?.(message);
    } catch {
      fail(`the server printed a line that is not a message: ${line}`);
    }
  });
  const send = (message) =>
    child.stdin.write(`${JSON.stringify({ jsonrpc: "2.0", ...message })}\n`);
  let id = 0;
  return {
    send,
    request(method, params) {
      id += 1;
      const answer = new Promise((done) => waiting.set(id, done));
      send({ id, method, params });
      return Promise.race([answer, failed]);
    },
    /** End the input, and kill a server that does not stop. */
    async close() {
      clearTimeout(timer);
      const kill = setTimeout(() => child.kill("SIGKILL"), CLOSE_MS);
      child.stdin.end();
      await stopped;
      clearTimeout(kill);
      // A process that the server started can keep the output open.
      child.stdout.destroy();
    },
  };
}

/** The reason why the server did not return the report, or null. */
function problem(response, kind) {
  const report = response.result?.structuredContent;
  if (response.result?.isError !== false || !report) {
    return JSON.stringify(response.error ?? response.result);
  }
  return report.kind === kind ? null : `the report has the kind ${report.kind}, not ${kind}`;
}

async function run(server, cargoFallow, root) {
  const client = connect(server, cargoFallow, root);
  let failures = 0;
  try {
    const { error } = await client.request("initialize", {
      protocolVersion: "2025-11-25",
      capabilities: {},
      clientInfo: { name: "cargo-fallow-mcp-smoke", version: "0" },
    });
    if (error) throw new Error(`the server refused initialize: ${JSON.stringify(error)}`);
    client.send({ method: "notifications/initialized" });
    for (const [name, args, kind] of ROUTES) {
      const reason = problem(
        await client.request("tools/call", { name, arguments: { ...args, root } }),
        kind,
      );
      if (reason) failures += 1;
      console.log(`${reason ? "FAIL" : "ok"} ${name} ${args.kind}${reason ? `: ${reason}` : ""}`);
    }
  } finally {
    await client.close();
  }
  return failures === 0 ? 0 : 1;
}

async function main(server, cargoFallow) {
  const folder = mkdtempSync(join(tmpdir(), "cargo-fallow-mcp-"));
  const root = join(folder, "project");
  try {
    writeProject(root);
    return await run(server, cargoFallow ?? download(folder), root);
  } finally {
    rmSync(folder, { recursive: true, force: true });
  }
}

const paths = process.argv.slice(2);
const pinned = process.platform === "linux" && process.arch === "x64";
if (paths.length !== 2 && !(paths.length === 1 && pinned)) {
  console.error("Usage: cargo-fallow-mcp-smoke.mjs <fallow-mcp> [<cargo-fallow>]");
  console.error(`Without <cargo-fallow>, Linux x64 downloads cargo-fallow ${VERSION}.`);
  process.exit(2);
}
process.exitCode = await main(...paths.map((path) => resolve(path)));
