import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import {
  chmodSync,
  existsSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  writeFileSync,
} from "node:fs";
import { dirname, join, resolve } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import * as compare from "./compare-binaries.mjs";
import { makeTempDir } from "./lib/temp-dir.mjs";
import { commandArgs, normalize, parseArgs, parseUserCpu, verdict } from "./compare-binaries.mjs";

const SCRIPT_DIR = dirname(fileURLToPath(import.meta.url));
const SCRIPT_PATH = resolve(SCRIPT_DIR, "compare-binaries.mjs");

const runScript = (args, options = {}) =>
  spawnSync(process.execPath, [SCRIPT_PATH, ...args], {
    encoding: "utf8",
    timeout: 30_000,
    ...options,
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
  const dir = makeTempDir("compare-binaries-");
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
    architecture: { elapsed_ms: ms },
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
  assert.deepEqual(commandArgs(" duplication  --mode loose "), ["duplication", "--mode", "loose"]);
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
  assert.deepEqual(opts.commands, ["bare", "security", "health", "duplication"]);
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
  const opts = parseArgs(["--base=a", "--head=b", "--command", "duplication", "--command=health"]);
  assert.deepEqual(opts.commands, ["duplication", "health"]);
  assert.equal(opts.base, resolve("a"));
});

// A fake fallow binary with a parse cache. With the cache on, it reads
// `cache.bin` from FALLOW_CACHE_DIR, or from `<root>/.fallow` without it. A
// relative FALLOW_CACHE_DIR resolves inside the root, as in fallow. A
// cache of the same `version` replays the cached `fact`; the binary then
// writes its own `fact`. `--performance` prints the cache counts on stderr.
const cacheBin = (dir, name, { version, fact, writeCache = true, counts = true }) => {
  const path = join(dir, name);
  writeFileSync(
    path,
    `#!${process.execPath}
const fs = require("node:fs");
const path = require("node:path");
const args = process.argv.slice(2);
const root = args[args.indexOf("--root") + 1];
const dir = args.includes("--no-cache") ? null : path.resolve(root, process.env.FALLOW_CACHE_DIR ?? ".fallow");
const file = dir && path.join(dir, "cache.bin");
const cached = file && fs.existsSync(file) ? JSON.parse(fs.readFileSync(file, "utf8")) : null;
const reused = cached !== null && cached.version === ${version};
if (${counts} && args.includes("--performance")) {
  const rejection = cached === null ? "absent" : reused ? null : "version-mismatch";
  const doc = { cache_hits: reused ? 1 : 0, cache_misses: reused ? 0 : 1 };
  if (rejection) doc.cache_rejection = { reason: rejection };
  process.stderr.write(JSON.stringify(doc) + "\\n");
}
if (file && ${writeCache}) {
  fs.mkdirSync(dir, { recursive: true });
  fs.writeFileSync(file, JSON.stringify({ version: ${version}, fact: ${JSON.stringify(fact)} }));
}
process.stdout.write(JSON.stringify({ kind: "dead-code", facts: [reused ? cached.fact : ${JSON.stringify(fact)}] }));
`,
  );
  chmodSync(path, 0o755);
  return path;
};

const replay = (base, head, options = {}) => {
  const { dir, project, outDir } = fixture();
  const result = runScript(
    [
      "--cache-replay",
      "--base",
      cacheBin(dir, "base", base),
      "--head",
      cacheBin(dir, "head", head),
      "--project",
      project,
      "--command",
      "bare",
      "--out-dir",
      outDir,
    ],
    options,
  );
  return { ...result, dir, project, artifacts: join(outDir, "proj") };
};

test("cache replay reports STALE when the candidate replays facts of the baseline", () => {
  const result = replay({ version: 1, fact: "old" }, { version: 1, fact: "new" });
  assert.equal(result.status, 1, result.stdout + result.stderr);
  assert.match(result.stdout, /^STALE\s+proj\s+bare\s+exit 0\/0\s+reuse 1 cached 0 parsed/m);
  const diff = readFileSync(join(result.artifacts, "bare.diff"), "utf8");
  assert.match(diff, /^-\s+"new"/m);
  assert.match(diff, /^\+\s+"old"/m);
  const summaryPath = join(result.artifacts, "bare.replay-summary.json");
  const summary = JSON.parse(readFileSync(summaryPath, "utf8"));
  assert.deepEqual(summary.exits, {
    seed: 0,
    replay: 0,
    reference: 0,
    probe: 0,
    probeReference: 0,
  });
  for (const run of ["seed", "replay", "reference", "probe", "probeReference"]) {
    assert.ok(existsSync(join(result.artifacts, `bare.${run}.stderr.txt`)), run);
  }
});

test("cache replay reports NOT_REUSED when the candidate refuses the cache version", () => {
  const result = replay({ version: 1, fact: "old" }, { version: 2, fact: "new" });
  assert.equal(result.status, 0, result.stdout + result.stderr);
  assert.match(result.stdout, /^NOT_REUSED\s+proj\s+bare.*reuse refused: version-mismatch/m);
});

test("cache replay reports IDENTICAL and leaves the project cache alone", () => {
  const result = replay({ version: 1, fact: "same" }, { version: 1, fact: "same" });
  assert.equal(result.status, 0, result.stdout + result.stderr);
  assert.match(result.stdout, /^IDENTICAL\s+proj\s+bare/m);
  assert.equal(existsSync(join(result.project, ".fallow")), false);
});

test("cache replay reports ERROR when the replay can show no cache reuse", () => {
  const same = { version: 1, fact: "same" };
  for (const [base, head, note] of [
    [{ ...same, writeCache: false }, same, /seed: the baseline wrote no cache/],
    [same, { ...same, counts: false }, /probe: the replay reused no cache \(reuse unknown\)/],
  ]) {
    const result = replay(base, head);
    assert.equal(result.status, 1, result.stdout + result.stderr);
    assert.match(result.stdout, /^ERROR\s+proj\s+bare/m);
    assert.match(result.stderr, note);
  }
});

test("replayVerdict needs proof of reuse before it trusts a match", () => {
  const ok = { normalized: "{}\n", error: null };
  const runs = { seed: ok, probe: ok, probeReference: ok, replay: ok, reference: ok };
  const reuse = (hits, rejection = null) => ({ hits, misses: 0, rejection });
  assert.equal(compare.replayVerdict({ ...runs, reuse: reuse(2) }), "IDENTICAL");
  assert.equal(compare.replayVerdict({ ...runs, reuse: reuse(0) }), "ERROR");
  assert.equal(
    compare.replayVerdict({ ...runs, reuse: reuse(0, "config-hash-mismatch") }),
    "ERROR",
  );
  assert.equal(compare.replayVerdict({ ...runs, reuse: null }), "ERROR");
  assert.equal(
    compare.replayVerdict({ ...runs, reuse: reuse(0, "version-mismatch") }),
    "NOT_REUSED",
  );
  const changed = { ...runs, replay: { normalized: "[]\n", error: null } };
  assert.equal(compare.replayVerdict({ ...changed, reuse: reuse(0, "version-mismatch") }), "STALE");
  const failed = { ...runs, seed: { normalized: null, error: "invalid report" } };
  assert.equal(compare.replayVerdict({ ...failed, reuse: reuse(2) }), "ERROR");
});

test("replayVerdict reads the probe report as well as the replay report", () => {
  const ok = { normalized: "{}\n", error: null };
  const runs = { seed: ok, probe: ok, probeReference: ok, replay: ok, reference: ok };
  const reuse = (hits, rejection = null) => ({ hits, misses: 0, rejection });
  const staleProbe = { ...runs, probe: { normalized: "[]\n", error: null } };
  assert.equal(compare.replayVerdict({ ...staleProbe, reuse: reuse(2) }), "STALE");
  assert.equal(
    compare.replayVerdict({ ...staleProbe, reuse: reuse(0, "version-mismatch") }),
    "STALE",
  );
  const failedProbe = { ...runs, probe: { normalized: null, error: "invalid report" } };
  assert.equal(compare.replayVerdict({ ...failedProbe, reuse: reuse(2) }), "ERROR");
});

test("probeArgs keeps the config option of the command", () => {
  assert.deepEqual(compare.probeArgs(["health", "--config", "a.json", "--score"]), [
    "dead-code",
    "--performance",
    "--config",
    "a.json",
  ]);
  assert.deepEqual(compare.probeArgs(["-c", "b.json"]).slice(2), ["-c", "b.json"]);
  assert.deepEqual(compare.probeArgs(["--config=c.json"]).slice(2), ["--config=c.json"]);
  assert.deepEqual(compare.probeArgs([]), ["dead-code", "--performance"]);
});

test("cache replay keeps its caches out of the project with a relative TMPDIR", () => {
  const cwd = makeTempDir("compare-binaries-cwd-");
  mkdirSync(join(cwd, "temp"));
  const same = { version: 1, fact: "same" };
  const result = replay(same, same, { cwd, env: { ...process.env, TMPDIR: "temp" } });
  assert.equal(result.status, 0, result.stdout + result.stderr);
  assert.match(result.stdout, /^IDENTICAL\s+proj\s+bare/m);
  assert.deepEqual(readdirSync(result.project), []);
});

test("parseArgs refuses the duplication command in a cache replay", () => {
  const replayArgs = ["--base", "a", "--head", "b", "--cache-replay"];
  assert.throws(
    () => parseArgs([...replayArgs, "--command", "duplication --mode loose"]),
    /cannot check the duplication command/,
  );
  assert.deepEqual(parseArgs([...replayArgs, "--command", "health"]).commands, ["health"]);
});

test("parseCacheUse reads one-line and multi-line performance JSON", () => {
  const doc = { cache_hits: 2, cache_misses: 1, cache_rejection: { reason: "absent" } };
  const expected = { hits: 2, misses: 1, rejection: "absent" };
  assert.deepEqual(compare.parseCacheUse(`noise\n${JSON.stringify(doc)}\n`), expected);
  assert.deepEqual(compare.parseCacheUse(`${JSON.stringify(doc, null, 2)}\n`), expected);
  assert.equal(compare.parseCacheUse('{"total_ms":1}\nwarning\n'), null);
});

test("parseArgs plans a working tree build for the candidate of a base ref", () => {
  const opts = parseArgs(["--base-ref", "main", "--cache-replay", "--project", "p"]);
  assert.deepEqual(opts.builds, [
    { side: "base", ref: "main" },
    { side: "head", ref: null },
  ]);
  assert.deepEqual(opts.commands, ["bare", "security", "health"]);
  const refs = parseArgs(["--base-ref", "a", "--head-ref", "b"]);
  assert.deepEqual(refs.builds, [
    { side: "base", ref: "a" },
    { side: "head", ref: "b" },
  ]);
  assert.deepEqual(parseArgs(["--base", "x", "--head", "y"]).builds, []);
  assert.throws(() => parseArgs(["--base", "x", "--base-ref", "y"]), /not both/);
  assert.throws(() => parseArgs(["--base-ref", " "]), /--base-ref must not be empty/);
});

const gitIn = (cwd, args) => {
  const result = spawnSync("git", args, { cwd, encoding: "utf8" });
  assert.equal(result.status, 0, result.stderr);
  return result.stdout.trim();
};

const worktreeCount = (repo) =>
  gitIn(repo, ["worktree", "list", "--porcelain"]).match(/^worktree /gm).length;

test("buildBinary builds a ref in a removed worktree and the working tree in place", () => {
  const repo = makeTempDir("compare-binaries-repo-");
  gitIn(repo, ["init", "--quiet"]);
  gitIn(repo, ["config", "user.email", "test@example.com"]);
  gitIn(repo, ["config", "user.name", "Test"]);
  gitIn(repo, ["config", "commit.gpgsign", "false"]);
  for (const content of ["one", "two"]) {
    writeFileSync(join(repo, "version.txt"), content);
    gitIn(repo, ["add", "version.txt"]);
    gitIn(repo, ["commit", "--quiet", "-m", content]);
  }
  writeFileSync(join(repo, "version.txt"), "dirty");
  const target = makeTempDir("compare-binaries-target-");
  const outDir = makeTempDir("compare-binaries-out-");
  const copy =
    'mkdir -p "$CARGO_TARGET_DIR/debug" && cp version.txt "$CARGO_TARGET_DIR/debug/fallow"';
  const options = {
    source: repo,
    outDir,
    build: ["sh", ["-c", copy]],
    env: { ...process.env, CARGO_TARGET_DIR: target },
  };
  const base = compare.buildBinary({ ...options, side: "base", ref: "HEAD~1" });
  const head = compare.buildBinary({ ...options, side: "head", ref: null });
  assert.equal(readFileSync(base, "utf8"), "one");
  assert.equal(readFileSync(head, "utf8"), "dirty");
  assert.equal(worktreeCount(repo), 1);
  assert.ok(existsSync(join(target, "compare-binaries", "debug", "fallow")));
  assert.ok(existsSync(join(outDir, "build", "base.log")));
  const failing = { ...options, side: "base", ref: "HEAD", build: ["sh", ["-c", "exit 3"]] };
  assert.throws(() => compare.buildBinary(failing), /build of the base HEAD failed; log: /);
  assert.equal(worktreeCount(repo), 1);
});
