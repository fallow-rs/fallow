import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import {
  chmodSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { commandArgs, normalize, parseArgs, parseUserCpu, verdict } from "./compare-binaries.mjs";

const SCRIPT_DIR = dirname(fileURLToPath(import.meta.url));
const SCRIPT_PATH = resolve(SCRIPT_DIR, "compare-binaries.mjs");

const runScript = (args) =>
  spawnSync(process.execPath, [SCRIPT_PATH, ...args], {
    encoding: "utf8",
    timeout: 30_000,
  });

// A fake fallow binary that prints JSON with a volatile timing field. Like
// fallow, it prints `next_steps` that depend on local state (here a random
// value) unless `FALLOW_SUGGESTIONS=off`. A `security` run prints `findings`
// when `extra` is set, and the exit code is `exitCode` for that run.
const fakeBin = (dir, name, { extra = false, exitCode = 0, stdout, stderr = "" } = {}) => {
  const path = join(dir, name);
  writeFileSync(
    path,
    `#!${process.execPath}
const args = process.argv.slice(2);
const security = args[0] === "security";
const out = { b: 1, elapsed_ms: process.pid, _meta: { telemetry: { analysis_run_id: String(process.pid) } }, a: { keep: args[0] } };
if (security && ${extra}) out.findings = ["x"];
if (!process.env.SKIP_FALLOW_AGENT_GUARD) out.guard = "missing";
if (process.env.FALLOW_SUGGESTIONS !== "off") out.next_steps = [String(Math.random())];
process.stdout.write(${JSON.stringify(stdout)} ?? JSON.stringify(out));
process.stderr.write(${JSON.stringify(stderr)});
process.exitCode = security ? ${exitCode} : 0;
`,
  );
  chmodSync(path, 0o755);
  return path;
};

const fixture = () => {
  const dir = mkdtempSync(join(tmpdir(), "compare-binaries-"));
  const project = join(dir, "proj");
  mkdirSync(project);
  return { dir, project, outDir: join(dir, "out") };
};

test("normalize masks only measured values and sorts object keys", () => {
  const report = (ms) => ({
    z: 1,
    elapsed_ms: ms,
    _meta: { telemetry: { analysis_run_id: String(ms) } },
    nested: [{ timing: {}, duration_s: 2, b: 2, a: 1, generated_at: "now" }],
  });
  assert.deepEqual(normalize(report(5)), normalize(report(9)));
  assert.equal(
    JSON.stringify(normalize(report(5)).nested),
    '[{"a":1,"b":2,"duration_s":2,"generated_at":"now","timing":{}}]',
  );
});

test("normalize preserves field presence, types, stable IDs and array order", () => {
  const run = (report) => ({ normalized: JSON.stringify(normalize(report)) });
  for (const [before, after] of [
    [{}, { finding_id: null }],
    [{}, { elapsed_ms: null }],
    [{ elapsed_ms: 5 }, {}],
    [{ elapsed_ms: null }, { elapsed_ms: 5 }],
    [{ elapsed_ms: 5 }, { elapsed_ms: "5" }],
    [{ _meta: { telemetry: {} } }, { _meta: { telemetry: { analysis_run_id: "id" } } }],
    [{ finding_id: "a" }, { finding_id: "b" }],
    [{ findings: [1, 2] }, { findings: [2, 1] }],
    [{ actions: ["fix", "read"] }, { actions: ["read", "fix"] }],
    [{ nested: { elapsed_ms: 10 } }, { nested: { elapsed_ms: 20 } }],
    [{ duration_ms: 1 }, { duration_ms: 2 }],
    [{ mutants: { "*": { duration_ms: 1 } } }, { mutants: { "*": { duration_ms: 2 } } }],
    [{ mutants: [{ time_cap_ms: 1 }] }, { mutants: [{ time_cap_ms: 2 }] }],
    [
      { "_meta/telemetry": { analysis_run_id: "a" } },
      { "_meta/telemetry": { analysis_run_id: "b" } },
    ],
    [JSON.parse('{"__proto__":{"elapsed_ms":1}}'), {}],
  ]) {
    assert.equal(verdict(run(before), run(after)), "DIFF", JSON.stringify(after));
  }
});

test("normalize masks nested measurements without dropping their siblings", () => {
  const report = (ms) => ({
    check: { elapsed_ms: ms },
    dead_code: { elapsed_ms: ms },
    _meta: { check: { type_aware: { phase_timings_ms: { diagnostics: ms, queries: 3 } } } },
    mutants: [{ duration_ms: ms, attempts: [{ duration_ms: ms, status: "timeout" }] }],
  });
  const input = report(5);
  assert.deepEqual(normalize(input), report(0));
  assert.deepEqual(input, report(5));
});

test("commandArgs maps bare to no arguments and splits the rest", () => {
  assert.deepEqual(commandArgs("bare"), []);
  assert.deepEqual(commandArgs("security"), ["security"]);
  assert.deepEqual(commandArgs(" dupes  --mode semantic "), ["dupes", "--mode", "semantic"]);
});

test("parseUserCpu reads the last user line of time -p output", () => {
  assert.equal(parseUserCpu("noise\nreal 1.50\nuser 0.42\nsys 0.10\n"), 0.42);
  assert.equal(parseUserCpu("no timing here"), null);
});

test("verdict reports ERROR when a run has no JSON", () => {
  const ok = { normalized: '{"findings":[]}\n', error: null };
  assert.equal(verdict(ok, { ...ok }), "IDENTICAL");
  assert.equal(verdict(ok, { normalized: "[]\n", error: null }), "DIFF");
  assert.equal(verdict(ok, { normalized: null, error: "output is not JSON" }), "ERROR");
  assert.equal(verdict({ normalized: null }, { normalized: null }), "ERROR");
});

test("parseArgs applies the default command set, which includes security", () => {
  const opts = parseArgs(["--base", "a", "--head", "b", "--project", "p"]);
  assert.deepEqual(opts.commands, ["bare", "security", "health", "dupes"]);
  assert.deepEqual(opts.projects, [resolve("p")]);
});

test("compare-binaries prints help", () => {
  const result = runScript(["--help"]);
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout, /Usage: node scripts\/compare-binaries\.mjs/);
  assert.match(result.stdout, /--command CMD/);
});

test("compare-binaries rejects missing binaries and unknown options", () => {
  assert.match(runScript(["--base", "a"]).stderr, /--base and --head are required/);
  assert.match(runScript(["--bogus"]).stderr, /Unknown argument: --bogus/);
});

test("compare-binaries reports IDENTICAL when only volatile keys differ", () => {
  const { dir, project, outDir } = fixture();
  const base = fakeBin(dir, "base");
  const head = fakeBin(dir, "head");
  const result = runScript([
    "--base",
    base,
    "--head",
    head,
    "--project",
    project,
    "--out-dir",
    outDir,
  ]);

  assert.equal(result.status, 0, result.stdout + result.stderr);
  const lines = result.stdout.split("\n").filter((line) => line.startsWith("IDENTICAL"));
  assert.equal(lines.length, 4);
  assert.match(lines[0], /exit 0\/0/);
  assert.match(lines[0], /user /);
  const normalized = JSON.parse(readFileSync(join(outDir, "proj", "bare.base.json"), "utf8"));
  assert.deepEqual(normalized, {
    elapsed_ms: 0,
    _meta: { telemetry: { analysis_run_id: "<run-id>" } },
    a: { keep: "--root" },
    b: 1,
  });
});

const compareSecurity = (before, after) => {
  const { dir, project, outDir } = fixture();
  const result = runScript([
    "--base",
    fakeBin(dir, "base", before),
    "--head",
    fakeBin(dir, "head", after),
    "--project",
    project,
    "--command",
    "security",
    "--out-dir",
    outDir,
  ]);
  return { ...result, artifacts: join(outDir, "proj") };
};

test("compare-binaries reports a change to the provider timeout", () => {
  const report = (timeout) => ({
    stdout: JSON.stringify({ completion: { limits: { timeout_ms: timeout } } }),
  });
  const result = compareSecurity(report(1000), report(1500));
  assert.equal(result.status, 1);
  assert.match(result.stdout, /^DIFF/m);
  assert.match(readFileSync(join(result.artifacts, "security.diff"), "utf8"), /"timeout_ms": 1500/);
});

test("compare-binaries compares stderr even without a final newline", () => {
  const before = { stderr: "real 1.00\nuser 0.01\nsys 0.02\n" };
  const result = compareSecurity(before, { stderr: "warning" });
  assert.equal(result.status, 1);
  assert.match(result.stdout, /STDERR-MISMATCH/);
  for (const [side, expected] of [
    ["base", before.stderr],
    ["head", "warning"],
  ]) {
    assert.equal(
      readFileSync(join(result.artifacts, `security.${side}.stderr.txt`), "utf8"),
      expected,
    );
  }
});

test("compare-binaries accepts matching security gate failures", () => {
  const run = { exitCode: 8, stdout: '{"kind":"security","gate":{"verdict":"fail"}}' };
  const result = compareSecurity(run, run);
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout, /^IDENTICAL.*exit 8\/8/m);
});

test("compare-binaries rejects matching errors, skipped runs and empty reports", () => {
  for (const run of [
    { exitCode: 2 },
    { exitCode: 8 },
    { stdout: '{"error":true,"message":"invalid config"}' },
    { stdout: '{"skipped":true}' },
    { stdout: '{"status":"skipped","reason":"missing fixture"}' },
    { stdout: '{"kind":"combined","elapsed_ms":1}' },
    { stdout: "" },
    { stdout: "{}" },
    { stdout: "null" },
    { stdout: "[]" },
  ]) {
    const result = compareSecurity(run, run);
    assert.equal(result.status, 1, JSON.stringify(run));
    assert.match(result.stdout, /^ERROR/m);
    assert.match(result.stderr, /base:/);
  }
});

test("parseArgs rejects a blank project or command", () => {
  for (const option of ["--project", "--command"]) {
    assert.throws(() => parseArgs(["--base=a", "--head=b", option, " "]), /must not be empty/);
  }
});

test("compare-binaries fails and writes a diff when only an opt-in command differs", () => {
  const { dir, project, outDir } = fixture();
  const base = fakeBin(dir, "base");
  const head = fakeBin(dir, "head", { extra: true });
  const result = runScript([
    "--base",
    base,
    "--head",
    head,
    "--project",
    project,
    "--out-dir",
    outDir,
  ]);

  assert.equal(result.status, 1);
  assert.match(result.stdout, /^IDENTICAL\s+proj\s+bare/m);
  assert.match(result.stdout, /^DIFF\s+proj\s+security/m);
  const diff = readFileSync(join(outDir, "proj", "security.diff"), "utf8");
  assert.match(diff, /^\+\s+"findings"/m);
});

test("compare-binaries fails on an exit-code mismatch with identical output", () => {
  const { dir, project, outDir } = fixture();
  const base = fakeBin(dir, "base");
  const head = fakeBin(dir, "head", { exitCode: 1 });
  const result = runScript([
    "--base",
    base,
    "--head",
    head,
    "--project",
    project,
    "--command",
    "security",
    "--out-dir",
    outDir,
  ]);

  assert.equal(result.status, 1);
  assert.match(result.stdout, /^IDENTICAL\s+proj\s+security\s+exit 0\/1 EXIT-MISMATCH/m);
  assert.equal(existsSync(join(outDir, "proj", "security.diff")), false);
});

test("parseArgs rejects an inherited object key as an option", () => {
  assert.throws(
    () => parseArgs(["constructor", "x", "--base", "a", "--head", "b"]),
    /Unknown argument: constructor/,
  );
});

test("parseArgs rejects a fractional --timeout-ms", () => {
  assert.throws(
    () => parseArgs(["--base", "a", "--head", "b", "--timeout-ms", "1.5"]),
    /--timeout-ms must be a positive integer/,
  );
});

test("parseArgs reads inline values and repeated options", () => {
  const opts = parseArgs(["--base=a", "--head=b", "--command", "dupes", "--command=health"]);
  assert.deepEqual(opts.commands, ["dupes", "health"]);
  assert.equal(opts.base, resolve("a"));
});
