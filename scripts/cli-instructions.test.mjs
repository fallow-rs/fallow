import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmodSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";
import { makeTempDir } from "./lib/temp-dir.mjs";

const REPO_ROOT = fileURLToPath(new URL("..", import.meta.url));
const SCRIPT = join(REPO_ROOT, "benchmarks", "cli-instructions.sh");
const PROJECTS = ["preact", "zod", "vue-core"];
const COMMANDS = ["dead-code"];
const STATES = ["cold", "warm"];

const run = (args) => spawnSync("bash", [SCRIPT, ...args], { encoding: "utf8" });

/** Parse the generated codspeed.yml into `{ name, exec }` pairs. */
const parseConfig = (text) => {
  const entries = [];
  const lines = text.split("\n");
  for (let index = 0; index < lines.length; index += 1) {
    const name = lines[index].match(/^ {2}- name: (.*)$/);
    if (!name) {
      continue;
    }
    const exec = lines[index + 1].match(/^ {4}exec: (.*)$/);
    assert.ok(exec, `benchmark ${name[1]} has an exec line`);
    entries.push({ name: JSON.parse(name[1]), exec: JSON.parse(exec[1]) });
  }
  return entries;
};

test("config lists one benchmark per project, command and cache state", () => {
  const work = makeTempDir("fallow-cli-instructions-");
  const result = run(["config", "--fallow-bin", "/opt/fallow", "--work-dir", work]);
  assert.equal(result.status, 0, result.stderr);

  const entries = parseConfig(result.stdout);
  const expected = PROJECTS.flatMap((project) =>
    COMMANDS.flatMap((command) => STATES.map((state) => `cli ${project} ${command} (${state})`)),
  );
  assert.deepEqual(
    entries.map((entry) => entry.name),
    expected,
  );

  for (const { name, exec } of entries) {
    const args = exec.split(" ");
    assert.equal(args[0], "/opt/fallow", name);
    assert.ok(exec.includes("--threads 1"), `${name} pins one thread`);
    assert.ok(
      exec.includes(`--config ${join(work, "fallow-bench.json")}`),
      `${name} uses the bench config`,
    );
    assert.equal(args.includes("--no-cache"), name.endsWith("(cold)"), `${name} cache flag`);
  }
});

test("the challenge suite measures cold dead-code runs with the default thread count", () => {
  const work = makeTempDir("fallow-cli-challenge-");
  const options = ["--suite", "challenge", "--fallow-bin", "/opt/fallow", "--work-dir", work];
  const result = run(["config", ...options]);
  assert.equal(result.status, 0, result.stderr);

  const entries = parseConfig(result.stdout);
  assert.deepEqual(
    entries.map((entry) => entry.name),
    ["vue-core", "query", "astro", "next.js"].map((project) => `cli ${project} dead-code (cold)`),
  );
  for (const { name, exec } of entries) {
    const project = name.split(" ")[1];
    const report = join(work, "reports", `${project}-dead-code-cold.json`);
    const config = join(work, "fallow-bench.json");
    // The full tail of the command, so an added flag such as --threads fails.
    const command = `sh ${report} /opt/fallow dead-code --quiet --format json --config ${config} --root ${join(work, project)} --no-cache`;
    assert.ok(exec.endsWith(command), exec);
    assert.match(exec, /export CI=true FALLOW_SUGGESTIONS=off;/u, name);
  }

  const unknown = run(["config", "--suite", "other", "--fallow-bin", "/opt/fallow"]);
  assert.equal(unknown.status, 2);
  assert.match(unknown.stderr, /Unknown suite: other/u);
});

// An entry can skip the analysis only while it is measured. Its reports then
// look valid but do not hold the findings of the base binary.
test("check-reports compares the measured reports with a base binary", () => {
  const work = makeTempDir("fallow-cli-base-");
  mkdirSync(join(work, "reports"));
  const base = join(work, "base");
  const head = join(work, "head");
  const report = (elapsed, extra) =>
    `echo '{"kind":"dead-code","elapsed_ms":${elapsed},"_meta":{"telemetry":{"analysis_run_id":"run_${elapsed}"}},${extra}}'`;
  writeExecutable(base, report(9, '"unused_files":["a.ts"]'));
  const options = ["--suite", "challenge", "--fallow-bin", head, "--work-dir", work];
  const check = (body) => {
    writeExecutable(head, body);
    for (const { exec } of parseConfig(run(["config", ...options]).stdout)) {
      assert.equal(spawnSync("sh", ["-c", exec]).status, 0);
    }
    return run(["check-reports", ...options, "--base-bin", base]);
  };

  const same = check(report(3, '"unused_files":["a.ts"]'));
  assert.equal(same.status, 0, same.stderr);
  const skipped = check(report(0, '"skipped":true'));
  assert.equal(skipped.status, 1);
  assert.match(skipped.stderr, /'cli vue-core dead-code \(cold\)' reported other results/u);
});

// The CPU simulation rejects a measured process that starts a child process.
// `benchmark_dead_code_run_starts_no_git_process` in
// crates/cli/tests/integration/check_tests.rs proves that dead-code starts
// none under these settings.
test("the benchmark runs turn off the git-backed next steps", () => {
  const workflow = readFileSync(join(REPO_ROOT, ".github", "workflows", "bench.yml"), "utf8");
  for (const job of ["cli-instructions", "walltime-cli"]) {
    const block = workflow.split(`\n  ${job}:\n`)[1]?.split(/\n {2}\S/u)[0] ?? "";
    assert.match(block, /^ {6}FALLOW_SUGGESTIONS: 'off'$/m, job);
  }
  assert.match(readFileSync(SCRIPT, "utf8"), /^export FALLOW_SUGGESTIONS=off$/m);
});

const writeExecutable = (path, body) => {
  writeFileSync(path, `#!/bin/sh\n${body}\n`);
  chmodSync(path, 0o755);
};

// A stand-in for fallow: it prints a small report with the kind of its command.
const REPORT_STUB = `case "$1" in
  schema) echo '{"properties":{"rules":{"default":{}}}}' ;;
  dead-code) echo '{"kind":"dead-code","elapsed_ms":7}' ;;
  *) echo '{"kind":"combined","elapsed_ms":7}' ;;
esac`;

test("prepare keeps the unrelated files of the reports folder", () => {
  const work = makeTempDir("fallow-cli-prepare-");
  const unrelated = join(work, "reports", "keep.json");
  mkdirSync(join(work, "reports"));
  mkdirSync(join(work, "bin"));
  writeFileSync(unrelated, "{}");
  writeExecutable(join(work, "fallow"), REPORT_STUB);
  // The stand-in for git makes each clone a no-op.
  writeExecutable(join(work, "bin", "git"), "exit 0");

  for (const mode of [[], ["--walltime"]]) {
    const result = spawnSync(
      "bash",
      [SCRIPT, "prepare", ...mode, "--fallow-bin", join(work, "fallow"), "--work-dir", work],
      {
        encoding: "utf8",
        env: { ...process.env, PATH: `${join(work, "bin")}:${process.env.PATH}` },
      },
    );
    assert.equal(result.status, 0, result.stderr);
    assert.deepEqual(readdirSync(join(work, "reports")), ["keep.json"], mode.join(" "));
  }
});

// The CodSpeed runner reads the stdout of a benchmark slowly. A walltime
// command that writes its report there measures the runner and not fallow.
test("the walltime benchmarks write reports to files that check-reports verifies", () => {
  const work = makeTempDir("fallow-cli-walltime-");
  mkdirSync(join(work, "reports"));
  const fallow = join(work, "fallow");
  const stub = (body) => writeExecutable(fallow, body);
  const options = ["--walltime", "--fallow-bin", fallow, "--work-dir", work];
  const entries = parseConfig(run(["config", ...options]).stdout);
  assert.equal(entries.length, 12);
  const measure = () =>
    entries.map(({ exec }) => spawnSync("sh", ["-c", exec], { encoding: "utf8" }));

  stub(REPORT_STUB);
  for (const result of measure()) {
    assert.deepEqual([result.status, result.stdout], [0, ""]);
  }
  const valid = run(["check-reports", ...options]);
  assert.equal(valid.status, 0, valid.stderr);
  assert.match(valid.stderr, /ok: cli vue-core bare \(warm\), 35 bytes, elapsed_ms 7/u);

  // Only the last benchmark gets an invalid report, so the check must read
  // each row.
  const last = join(work, "reports", "vue-core-bare-warm.json");
  for (const content of [
    "",
    '{"kind":"combined","elapsed_ms":7',
    '{"kind":"dead-code","elapsed_ms":7}',
    ...["NaN", "null", "false", "-1", "1.5"].map(
      (value) => `{"kind":"combined","elapsed_ms":${value}}`,
    ),
  ]) {
    writeFileSync(last, content);
    const invalid = run(["check-reports", ...options]);
    assert.equal(invalid.status, 1, content);
    assert.match(invalid.stderr, /'cli vue-core bare \(warm\)' wrote no valid report/u);
  }

  stub("exit 3");
  for (const result of measure()) {
    assert.equal(result.status, 3);
  }

  const workflow = readFileSync(join(REPO_ROOT, ".github", "workflows", "bench.yml"), "utf8");
  const job = workflow.split("\n  walltime-cli:\n")[1].split(/\n {2}\S/u)[0];
  assert.match(job, /mode: walltime[\s\S]*cli-instructions\.sh check-reports --walltime/u);
});
