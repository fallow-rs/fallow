import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import {
  chmodSync,
  cpSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";
import { setTimeout as sleep } from "node:timers/promises";

import {
  daysOf,
  failedGates,
  gateName,
  parseArguments,
  summarizeCi,
  summarizeLocal,
} from "./gate-ledger.mjs";
import { parseLog, requiredGates } from "./lib/gate-log.mjs";
import { compareReceipts, differenceOf, formatComparison } from "./lib/receipt-comparison.mjs";

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const GUARD = join(repoRoot, ".claude/hooks/pre-bash-guard.py");
const LEDGER = join(repoRoot, "scripts/gate-ledger.mjs");
const RECEIPTS = join(repoRoot, "scripts/gate-receipts.mjs");
const HK_PKL = readFileSync(join(repoRoot, "hk.pkl"), "utf8");

const ciRun = (created, sha, failedFirst = [], more = {}) => ({
  branch: "o/r:feat",
  created,
  sha,
  attempt: 1,
  conclusion: failedFirst.length > 0 ? "failure" : "success",
  failedFirst,
  failedLast: failedFirst,
  ...more,
});

const only = (rows, gate) => rows.gates.find((row) => row.gate === gate);

test("a CI gate counts as fixed, flaky, again or open after its next complete run", () => {
  const rows = summarizeCi([
    ciRun("2026-12-01T03:00:00Z", "c", ["lint"]),
    ciRun("2026-12-01T01:00:00Z", "a", ["test", "lint"]),
    ciRun("2026-12-01T01:30:00Z", "x", [], { conclusion: "cancelled" }),
    ciRun("2026-12-01T02:00:00Z", "b", ["lint"]),
    ciRun("2026-12-01T01:00:00Z", "z", ["doc"], {
      branch: "o/r:other",
      attempt: 2,
      failedLast: [],
    }),
  ]);
  const counts = ({ fired, fixed, flaky, again, open }) => ({ fired, fixed, flaky, again, open });
  assert.equal(rows.runs, 5);
  assert.equal(rows.red, 4);
  assert.deepEqual(counts(only(rows, "test")), { fired: 1, fixed: 1, flaky: 0, again: 0, open: 0 });
  assert.deepEqual(counts(only(rows, "lint")), { fired: 3, fixed: 0, flaky: 0, again: 2, open: 1 });
  assert.deepEqual(counts(only(rows, "doc")), { fired: 1, fixed: 0, flaky: 1, again: 0, open: 0 });
});

test("a failed job that no rerun started again stays failed in the last attempt", () => {
  const job = (databaseId, name, startedAt) => ({
    databaseId,
    name,
    startedAt,
    steps: { nodes: [{ name: "Run", conclusion: "FAILURE" }] },
  });
  const jobs = {
    all: {
      nodes: [
        job(1, "Check (2/3)", "2026-12-16T20:51:36Z"),
        job(2, "Deny", "2026-12-16T20:52:22Z"),
        job(3, "CI", "2026-12-16T21:08:01Z"),
      ],
    },
    latest: { nodes: [{ databaseId: 1 }, { databaseId: 3 }] },
  };
  assert.deepEqual(failedGates({ attempt: 2, lastAttemptStart: "2026-12-16T21:13:18Z" }, jobs), {
    failedFirst: ["Check / Run", "Deny / Run"],
    failedLast: ["Check / Run"],
  });
  assert.equal(gateName({ name: "MSRV (1.98)", steps: { nodes: [] } }), "MSRV (1.98) / no step");
});

test("only a push gate can be flaky in the local log, and a skip keeps its reason", () => {
  const line = (gate, commit, result, reason = "") =>
    ["2026-12-28T00:00:00Z", gate, commit, result, "tree", reason].join("\t");
  const rows = summarizeLocal(
    parseLog(
      [
        line("pre-push/clippy", "a", "fail"),
        line("pre-push/clippy", "a", "pass"),
        line("pre-commit/typos", "a", "fail"),
        line("pre-commit/typos", "a", "not-run"),
        line("pre-commit/typos", "a", "pass"),
        line("pre-commit/typos", "a", "skip", "HK_SKIP_STEPS"),
        "a line that a crash cut",
      ].join("\n"),
    ),
  );
  assert.equal(rows.lines, 6);
  assert.equal(only(rows, "pre-push/clippy").flaky, 1);
  assert.equal(only(rows, "pre-commit/typos").fixed, 1);
  assert.equal(only(rows, "pre-commit/typos").runs, 2);
  assert.deepEqual(rows.skips, [{ gate: "pre-commit/typos", reason: "HK_SKIP_STEPS", count: 1 }]);
});

test("the window holds both days, and wrong arguments stop the script", () => {
  const options = parseArguments(["--since", "2026-11-28", "--until", "2026-12-27"]);
  assert.equal(daysOf(options).length, 30);
  assert.equal(daysOf(parseArguments([], Date.parse("2026-12-28T10:00:00Z"))).at(-1), "2026-12-28");
  assert.throws(() => parseArguments(["--since", "2026-02-30"]), /--since must be a date/u);
  assert.throws(() => parseArguments(["--only", "both"]), /--only must be/u);
  assert.throws(() => parseArguments(["--days", "2", "--since", "2026-12-01"]), /exclude/u);
});

// A clone of the parts of this repository that the hooks need, with one commit.
const createRepo = (t) => {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "gate-ledger-")));
  // A step writes its line in the background, and that write can add a file
  // while the cleanup runs. The retries wait for the write to end.
  t.after(() => rmSync(root, { recursive: true, force: true, maxRetries: 10, retryDelay: 20 }));
  mkdirSync(join(root, "scripts"));
  mkdirSync(join(root, "crates/cli"), { recursive: true });
  writeFileSync(join(root, "crates/cli/AGENTS.md"), "");
  for (const name of ["gate-log.sh", "gate-run.sh", "hook-not-run.sh", "hook-tool-hint.sh"])
    cpSync(join(repoRoot, "scripts", name), join(root, "scripts", name));
  const env = { ...process.env };
  for (const name of Object.keys(env)) if (/^(?:GIT_|HK_|GATE_)/u.test(name)) delete env[name];
  const git = (...args) => execFileSync("git", args, { cwd: root, env, encoding: "utf8" }).trim();
  git("init", "--quiet");
  git("config", "user.name", "T");
  git("config", "user.email", "t@example.invalid");
  git("config", "commit.gpgsign", "false");
  git("commit", "--quiet", "--allow-empty", "-m", "x");
  const log = join(root, ".git/gate-ledger/log.tsv");
  const lines = () => (existsSync(log) ? parseLog(readFileSync(log, "utf8")) : []);
  const verdicts = () => lines().map(({ gate, result, reason }) => [gate, result, reason]);
  return { root, env, git, log, lines, verdicts };
};

// The shell code that hk.pkl puts around the check of each step.
const stepCommand = (gate, check) => {
  // Take the choice of the wrapper from hk.pkl too, so a push step that loses
  // its receipt fails here.
  const [, hook, then, otherwise] = /if \(hook == "([\w-]+)"\) (\w+)\(.*\n\s*else (\w+)\(/u.exec(
    HK_PKL,
  );
  const wrapper = gate.startsWith(`${hook}/`) ? then : otherwise;
  const template = new RegExp(
    `^local function ${wrapper}\\(.*\\n {2}"(export GATE_NOT_RUN=.*)"$`,
    "mu",
  ).exec(HK_PKL)[1];
  return template
    .replaceAll("\\(gate)", gate)
    .replaceAll("\\(check)", check)
    .replaceAll('\\"', '"')
    .replaceAll("\\n", "\n");
};

const runStep = ({ root, env }, check, gate = "pre-commit/demo", input = "") =>
  spawnSync("sh", ["-o", "errexit", "-c", stepCommand(gate, check)], {
    cwd: root,
    env,
    encoding: "utf8",
    input,
  });

// A step writes its line in the background, so wait until the line is there.
const waitForLines = async ({ lines }, count) => {
  for (let tries = 0; lines().length < count && tries < 500; tries += 1) await sleep(20);
  return lines();
};

test("a hook step adds one line and keeps its exit status", async (t) => {
  const repo = createRepo(t);
  const steps = [
    ["true", 0, "pass"],
    ["if true; then exit 3; fi", 3, "fail"],
    ["false\ntrue", 1, "fail"],
    ["sh scripts/hook-tool-hint.sh typos", 0, "not-run"],
    ["exit 137", 137, "aborted"],
    ["true", 0, "pass"],
  ];
  for (const [index, [check, status, result]] of steps.entries()) {
    assert.equal(runStep(repo, check).status, status, check);
    const lines = await waitForLines(repo, index + 1);
    assert.deepEqual(
      lines.map((line) => line.result),
      steps.slice(0, index + 1).map(([, , expected]) => expected),
      `${check}: ${result}`,
    );
  }
  const [first] = repo.lines();
  assert.equal(first.gate, "pre-commit/demo");
  assert.equal(first.commit, repo.git("rev-parse", "HEAD"));
  assert.equal(first.worktree, basename(repo.root));
  assert.deepEqual([first.tree, first.exit], ["staged", 0]);
});

// A repository with a clean tree and the hooks of this repository.
const createCleanRepo = (t) => {
  const repo = createRepo(t);
  writeFileSync(join(repo.root, "hk.pkl"), HK_PKL);
  repo.git("add", "--all");
  repo.git("commit", "--quiet", "-m", "hooks");
  const push = async (check, gates = requiredGates(HK_PKL), input = "") => {
    const before = repo.lines().length;
    const results = gates.map((gate) => runStep(repo, check, gate, input));
    await waitForLines(repo, before + gates.length);
    return results;
  };
  const receipts = (...args) => {
    const options = { cwd: repo.root, env: repo.env, encoding: "utf8" };
    const result = spawnSync(process.execPath, [RECEIPTS, "--json", ...args], options);
    assert.equal(result.status, 0, result.stderr);
    return JSON.parse(result.stdout);
  };
  const verdictOf = (gate, ...args) => {
    const { verdict, exit, reason } = receipts(...args).receipts.find((row) => row.gate === gate);
    return [verdict, exit, reason];
  };
  return { ...repo, push, receipts, verdictOf };
};

const FMT = "pre-push/cargo-fmt";

test("a later commit has no receipt, and the checked commit keeps its receipts", async (t) => {
  const repo = createCleanRepo(t);
  await repo.push("true");
  const checked = repo.git("rev-parse", "HEAD");
  const { summary, receipts } = repo.receipts();
  assert.equal(summary.passed, receipts.length);
  assert.equal(summary.required, requiredGates(HK_PKL).length);
  repo.git("commit", "--quiet", "--amend", "-m", "the same tree in another commit");
  assert.equal(repo.receipts().summary.passed, 0);
  assert.deepEqual(repo.verdictOf(FMT), ["not run", null, "no run for this commit"]);
  assert.deepEqual(repo.verdictOf(FMT, checked), ["passed", 0, ""]);
});

test("a run on a dirty tree is not a receipt", async (t) => {
  const repo = createCleanRepo(t);
  const reason = "the tree had uncommitted or untracked files";
  writeFileSync(join(repo.root, "untracked"), "");
  await repo.push("true", [FMT]);
  assert.deepEqual(repo.verdictOf(FMT), ["not run", 0, reason]);
  rmSync(join(repo.root, "untracked"));
  writeFileSync(join(repo.root, "hk.pkl"), "edited");
  await repo.push("exit 1", [FMT]);
  assert.deepEqual(repo.verdictOf(FMT), ["not run", 1, reason]);
});

test("a commit or an edit during the run gives no receipt", async (t) => {
  const repo = createCleanRepo(t);
  const reason = "the commit or the tree changed during the run";
  const started = repo.git("rev-parse", "HEAD");
  await repo.push("sleep 1; git commit --quiet --allow-empty -m y", [FMT]);
  assert.deepEqual(repo.verdictOf(FMT, started), ["not run", 0, reason]);
  assert.deepEqual(repo.verdictOf(FMT), ["not run", null, "no run for this commit"]);
  // A slow first read of the state sees only the new commit.
  const bin = join(dirname(repo.root), `${basename(repo.root)}-bin`);
  t.after(() => rmSync(bin, { recursive: true, force: true }));
  mkdirSync(bin);
  const slow = `#!/bin/sh\n[ "$1" != --no-optional-locks ] || sleep 1\nPATH=\${PATH#*:} exec git "$@"\n`;
  writeFileSync(join(bin, "git"), slow);
  chmodSync(join(bin, "git"), 0o755);
  const env = { ...repo.env, PATH: `${bin}:${repo.env.PATH}` };
  const check = "git commit --quiet --allow-empty -m z; sleep 2";
  assert.equal(runStep({ ...repo, env }, check, FMT).status, 0);
  await waitForLines(repo, 2);
  assert.deepEqual(repo.verdictOf(FMT), ["not run", 0, reason]);
  // The state is read in the background, so the check waits before the edit.
  await repo.push("sleep 1; echo >new", [FMT]);
  assert.deepEqual(repo.verdictOf(FMT), ["not run", 0, reason]);
});

test("the last run on the clean commit decides between passed and failed", async (t) => {
  const repo = createCleanRepo(t);
  const [failed] = await repo.push("exit 3", [FMT]);
  assert.equal(failed.status, 3);
  assert.deepEqual(repo.verdictOf(FMT), ["failed", 3, ""]);
  await repo.push("true", [FMT]);
  assert.deepEqual(repo.verdictOf(FMT), ["passed", 0, ""]);
  await repo.push("false\ntrue", [FMT]);
  assert.deepEqual(repo.verdictOf(FMT), ["failed", 1, ""]);
  await repo.push("exit 143", [FMT]);
  const aborted = "the run ended with the status of a signal";
  assert.deepEqual(repo.verdictOf(FMT), ["not run", 143, aborted]);
});

test("a step that did not run its check has no receipt, also without a marker folder", async (t) => {
  const repo = createCleanRepo(t);
  const hint = "sh scripts/hook-tool-hint.sh cargo-fallow";
  await repo.push(hint, [FMT]);
  const nothing = "the gate had no tool or nothing to check";
  assert.deepEqual(repo.verdictOf(FMT), ["not run", 0, nothing]);
  const env = { ...repo.env, TMPDIR: join(repo.root, "missing") };
  assert.equal(runStep({ ...repo, env }, hint, FMT).status, 0);
  await waitForLines(repo, 2);
  assert.deepEqual(repo.verdictOf(FMT), ["not run", 0, "the run has no tree state"]);
});

test("a skipped hook or step shows as skipped, and does not cancel a receipt", async (t) => {
  const repo = createCleanRepo(t);
  assert.equal(guard(repo, "GATE_SKIP_REASON='server error' HK=0 git push"), false);
  const reason = "HK=0: server error";
  assert.equal(repo.receipts().summary.passed, 0);
  assert.deepEqual(repo.verdictOf(FMT), ["skipped", null, reason]);
  await repo.push("true", [FMT]);
  assert.equal(guard(repo, "git push --no-verify"), false);
  assert.deepEqual(repo.verdictOf(FMT), ["passed", 0, ""]);
  spawnSync("sh", ["scripts/gate-log.sh", "--skipped-steps", "pre-push", "js-lint"], {
    cwd: repo.root,
    env: { ...repo.env, HK_SKIP_STEPS: "js-lint" },
  });
  assert.deepEqual(repo.verdictOf("pre-push/js-lint"), ["skipped", null, "HK_SKIP_STEPS"]);
});

test("a note of a step goes in its line, and a gate with nothing to check is not required", async (t) => {
  const repo = createCleanRepo(t);
  const required = requiredGates(HK_PKL).length;
  const note = (text) => `echo '${text}' >"$GATE_NOT_RUN.note"`;
  await repo.push(note("reused the pass of tree 123"), [FMT]);
  assert.deepEqual(repo.verdictOf(FMT), ["passed", 0, "reused the pass of tree 123"]);
  assert.deepEqual(repo.receipts().summary, { required, passed: 1 });
  const clippy = "pre-push/cargo-clippy";
  await repo.push(`${note("no Rust input changed")}; sh scripts/hook-not-run.sh`, [clippy]);
  assert.deepEqual(repo.verdictOf(clippy), ["not needed", 0, "no Rust input changed"]);
  assert.deepEqual(repo.receipts().summary, { required: required - 1, passed: 1 });
  await repo.push("exit 1", [clippy]);
  assert.deepEqual(repo.verdictOf(clippy), ["failed", 1, ""]);
  assert.deepEqual(repo.receipts().summary, { required, passed: 1 });
  // A reason from a tree with other changes does not prove it for the commit.
  const structure = "pre-push/cargo-fallow";
  writeFileSync(join(repo.root, "untracked.txt"), "");
  await repo.push(`${note("no Rust input changed")}; sh scripts/hook-not-run.sh`, [structure]);
  assert.equal(repo.verdictOf(structure)[0], "not run");
});

test("a line without a tree state stays readable and is not a receipt", (t) => {
  const repo = createCleanRepo(t);
  const line = ["2026-12-28T03:00:00Z", FMT, repo.git("rev-parse", "HEAD"), "pass", "tree", ""];
  mkdirSync(dirname(repo.log), { recursive: true });
  writeFileSync(repo.log, `${line.join("\t")}\n`);
  assert.equal(repo.lines().length, 1);
  assert.deepEqual(repo.verdictOf(FMT), ["not run", null, "the run has no tree state"]);
  writeFileSync(repo.log, `${[...line, "clean", ""].join("\t")}\n`);
  assert.equal(repo.verdictOf(FMT)[0], "not run", "a pass without an exit status");
});

test("a push step keeps its input, output and exit status", async (t) => {
  const repo = createCleanRepo(t);
  const check = 'read -r line; echo "got $line"; echo problem >&2; exit 4';
  const [{ status, stdout, stderr }] = await repo.push(check, [FMT], "refs/heads/x\n");
  assert.deepEqual([status, stdout, stderr], [4, "got refs/heads/x\n", "problem\n"]);
  // Without the log script, nothing removes the start file of the step.
  rmSync(join(repo.root, "scripts/gate-log.sh"));
  const env = { ...repo.env, TMPDIR: repo.root };
  assert.equal(runStep({ ...repo, env }, "true", FMT).status, 0);
  assert.equal(runStep({ ...repo, env }, "exit 3", FMT).status, 3);
});

test("gate-run.sh records a command under its own text and keeps its exit status", (t) => {
  const repo = createCleanRepo(t);
  const start = (...args) =>
    spawnSync("sh", ["scripts/gate-run.sh", ...args], { cwd: repo.root, env: repo.env }).status;
  assert.equal(start("sh", "-c", "exit\t5"), 5);
  assert.deepEqual(repo.verdictOf("run/sh -c 'exit 5'"), ["failed", 5, ""]);
  assert.equal(start("sh", "-c", "exit", "5"), 0);
  assert.deepEqual(repo.verdictOf("run/sh -c 'exit 5'"), ["failed", 5, ""]);
  assert.deepEqual(repo.verdictOf("run/sh -c exit 5"), ["passed", 0, ""]);
  assert.equal(start("sh", "-c", ": it's"), 2);
  assert.deepEqual(repo.verdictOf("run/sh -c ': it'\\''s'"), ["failed", 2, ""]);
  assert.equal(start("true"), 0);
  assert.deepEqual(repo.verdictOf("run/true"), ["passed", 0, ""]);
  assert.equal(start("sh", "scripts/hook-not-run.sh"), 0);
  assert.equal(repo.verdictOf("run/sh scripts/hook-not-run.sh")[0], "not run");
  assert.equal(start(), 2);
  assert.equal(repo.receipts().summary.passed, 0);
});

test("the receipt check prints a table and refuses an unknown commit", (t) => {
  const repo = createCleanRepo(t);
  const options = { cwd: repo.root, env: repo.env, encoding: "utf8" };
  spawnSync("sh", ["scripts/gate-run.sh", "true", "a|b"], options);
  assert.equal(guard(repo, "GATE_SKIP_REASON='private note' HK=0 git push"), false);
  const withCommands = spawnSync(
    process.execPath,
    [RECEIPTS, "--markdown", "--commands"],
    options,
  ).stdout;
  assert.match(withCommands, /\| `run\/true 'a\\\|b'` \| passed \| exit 0,/u);
  const table = spawnSync(process.execPath, [RECEIPTS, "--markdown"], options);
  assert.equal(table.status, 0, table.stderr);
  assert.doesNotMatch(table.stdout, /run\/|private note/u);
  assert.match(table.stdout, /\| `pre-push\/cargo-fmt` \| skipped \| HK=0, /u);
  assert.match(table.stdout, /^0 of \d+ required gates passed on this commit\.$/mu);
  const unknown = spawnSync(process.execPath, [RECEIPTS, "nope"], options);
  assert.equal(unknown.status, 1);
  assert.match(unknown.stderr, /nope is not a commit/u);
  assert.throws(() => requiredGates("hooks {}"), /no pre-push steps/u);
});

const GATES = ["pre-push/a", "pre-push/b"];
const receipt = (gate, commit, more = {}) => ({
  time: "2026-12-29T00:00:00Z",
  gate,
  commit,
  result: "pass",
  worktree: "tree",
  reason: "",
  tree: "clean",
  exit: 0,
  ...more,
});
const pullRequest = (name, failedFirst = [], more = {}) =>
  ciRun("2026-12-29T01:00:00Z", name, failedFirst, { branch: `o/r:${name}`, ...more });

test("a pull request counts once, by the receipts from before its first complete CI run", () => {
  const lines = [
    receipt("pre-push/a", "all"),
    receipt("pre-push/b", "all"),
    receipt("pre-push/a", "late"),
    receipt("pre-push/b", "late", { time: "2026-12-29T02:00:00Z" }),
    receipt("pre-push/*", "skip", { result: "skip", tree: "", exit: null }),
    receipt("pre-push/a", "old", { tree: "", exit: null }),
    receipt("pre-commit/a", "none", { tree: "staged" }),
  ];
  const runs = [
    pullRequest("all"),
    pullRequest("next", ["lint"], { branch: "o/r:all", created: "2026-12-29T03:00:00Z" }),
    pullRequest("late", ["lint"]),
    pullRequest("skip"),
    pullRequest("old", ["lint"]),
    pullRequest("none", [], { conclusion: "failure" }),
    pullRequest("cancelled", ["lint"], { conclusion: "cancelled" }),
    pullRequest("early", ["lint"], { created: "2026-12-28T00:00:00Z" }),
  ];
  const { complete, incomplete, none, others, answer } = compareReceipts(runs, lines, () => GATES);
  assert.deepEqual(complete, { total: 1, failed: 0 });
  assert.deepEqual(incomplete, { total: 2, failed: 1 });
  assert.deepEqual(none, { total: 1, failed: 1 });
  assert.deepEqual(others, { total: 3, failed: 2 });
  assert.equal(answer, null);
  assert.equal(compareReceipts(runs, [], () => GATES).since, null);
});

test("the comparison gives an answer only with enough pull requests in both groups", () => {
  const compare = (count) => {
    const names = Array.from({ length: count }, (_, index) => `${index}`);
    const lines = names.flatMap((name) => GATES.map((gate) => receipt(gate, `with${name}`)));
    const runs = names.flatMap((name) => [
      pullRequest(`with${name}`, name.endsWith("0") ? ["lint"] : []),
      pullRequest(`without${name}`, name.endsWith("0") || name.endsWith("5") ? ["lint"] : []),
    ]);
    return compareReceipts(runs, lines, () => GATES);
  };
  assert.match(formatComparison(compare(199)).at(-1), /No answer yet/u);
  assert.match(
    formatComparison(compare(200)).at(-1),
    /Difference -10\.0 percentage points.*fewer CI failures/u,
  );
  // The published example of Newcombe (1998), method 10: 56/70 against 48/80.
  const { low, high } = differenceOf({ failed: 56, total: 70 }, { failed: 48, total: 80 });
  assert.deepEqual([low.toFixed(4), high.toFixed(4)], ["0.0524", "0.3339"]);
});

test("a step outside a repository removes its start file", async (t) => {
  const repo = createCleanRepo(t);
  const folder = join(repo.root, "tmp");
  mkdirSync(folder);
  rmSync(join(repo.root, ".git"), { recursive: true });
  const env = { ...repo.env, TMPDIR: folder, GIT_CEILING_DIRECTORIES: dirname(repo.root) };
  const seen = 'test -f "$GATE_NOT_RUN.start"';
  assert.equal(runStep({ ...repo, env }, seen, FMT).status, 0);
  for (let tries = 0; readdirSync(folder).length > 0 && tries < 500; tries += 1) await sleep(20);
  assert.deepEqual(readdirSync(folder), []);
});

test("a log that cannot be written changes no result and prints nothing", (t) => {
  const repo = createRepo(t);
  mkdirSync(repo.log, { recursive: true });
  for (const [check, status] of [
    ["true", 0],
    ["exit 3", 3],
  ]) {
    const result = runStep(repo, check);
    assert.deepEqual([result.status, result.stdout, result.stderr], [status, "", ""]);
  }
  rmSync(join(repo.root, "scripts/gate-log.sh"));
  assert.equal(runStep(repo, "true").status, 0);
  assert.equal(runStep(repo, "exit 3").status, 3);
});

test("HK_SKIP_STEPS adds a line for each skipped step of the hook", (t) => {
  const repo = createRepo(t);
  const report = [
    "scripts/gate-log.sh",
    "--skipped-steps",
    "pre-commit",
    "typos",
    "js-lint",
    "fmt",
  ];
  spawnSync("sh", report, {
    cwd: repo.root,
    env: { ...repo.env, HK_SKIP_STEPS: "js-lint,typos,other", GATE_SKIP_REASON: "a\tb" },
  });
  assert.deepEqual(repo.verdicts(), [
    ["pre-commit/typos", "skip", "HK_SKIP_STEPS: a b"],
    ["pre-commit/js-lint", "skip", "HK_SKIP_STEPS: a b"],
  ]);
});

const guard = ({ root, env }, command) => {
  const result = spawnSync("python3", [GUARD], {
    cwd: root,
    env,
    encoding: "utf8",
    input: JSON.stringify({ tool_name: "Bash", cwd: root, tool_input: { command } }),
  });
  assert.equal(result.status, 0, result.stderr);
  assert.equal(result.stderr, "");
  return result.stdout.includes('"deny"');
};

test("the command guard records blocks, passes and skips, without the command", (t) => {
  const repo = createRepo(t);
  assert.equal(guard(repo, "ls && git status"), false);
  assert.deepEqual(repo.verdicts(), []);
  assert.equal(guard(repo, "fallow dead-code"), true);
  assert.equal(guard(repo, "cargo run --bin fallow -- dead-code"), false);
  assert.equal(guard(repo, "SKIP_FALLOW_AGENT_GUARD=1 fallow dead-code"), false);
  assert.equal(guard(repo, "export SKIP_FALLOW_AGENT_GUARD=1; ls\nfallow audit"), false);
  assert.equal(guard(repo, "SKIP_FALLOW_AGENT_GUARD=1 true"), false);
  assert.equal(guard(repo, "cargo test --workspace"), true);
  assert.equal(guard(repo, "cargo test --workspace > log 2>&1"), false);
  assert.deepEqual(repo.verdicts(), [
    ["command-guard/installed-fallow", "fail", ""],
    ["command-guard/installed-fallow", "pass", ""],
    ["command-guard/installed-fallow", "skip", "SKIP_FALLOW_AGENT_GUARD"],
    ["command-guard/installed-fallow", "skip", "SKIP_FALLOW_AGENT_GUARD"],
    ["command-guard/*", "skip", "SKIP_FALLOW_AGENT_GUARD"],
    ["command-guard/cargo-output", "fail", ""],
    ["command-guard/cargo-output", "pass", ""],
  ]);
  assert.doesNotMatch(readFileSync(repo.log, "utf8"), /dead-code|cargo test/u);
});

test("the command guard records a commit or a push that skips a git hook", (t) => {
  const repo = createRepo(t);
  const skips = {
    "git commit --no-verify -m x": ["pre-commit/*", "--no-verify"],
    "git add a\ngit commit -anm x": ["pre-commit/*", "--no-verify"],
    'git commit -m "" --no-verify': ["pre-commit/*", "--no-verify"],
    "git push --no-verify origin HEAD; echo done": ["pre-push/*", "--no-verify"],
    "HK=0 git push": ["pre-push/*", "HK=0"],
    "export HK=0 && git push": ["pre-push/*", "HK=0"],
    "GATE_SKIP_REASON='server error' HK=0 git push": ["pre-push/*", "HK=0: server error"],
    "HK_SKIP_HOOK=pre-commit git commit -m x": ["pre-commit/*", "HK_SKIP_HOOK"],
    "git -c core.hooksPath=/dev/null commit -m x": ["pre-commit/*", "core.hooksPath"],
    "git commit --no-verify -F - <<'EOF'\ntext\nEOF": ["pre-commit/*", "--no-verify"],
  };
  for (const [command, [gate, reason]] of Object.entries(skips)) {
    rmSync(repo.log, { force: true });
    assert.equal(guard(repo, command), false);
    assert.deepEqual(repo.verdicts(), [[gate, "skip", reason]], command);
  }
  rmSync(repo.log, { force: true });
  for (const command of [
    "git commit -m 'explain --no-verify'",
    "git push -n",
    "cat > notes <<'EOF'\ngit push --no-verify\nEOF",
    `cd ${tmpdir()} && git commit --no-verify -m x`,
    `git -C ${tmpdir()} commit --no-verify -m x`,
    "HK=0 git push 'unbalanced",
  ])
    assert.equal(guard(repo, command), false);
  assert.deepEqual(repo.verdicts(), []);
});

test("the command guard gives the same verdict when the log cannot be written", (t) => {
  const repo = createRepo(t);
  mkdirSync(repo.log, { recursive: true });
  assert.equal(guard(repo, "fallow dead-code"), true);
  assert.equal(guard(repo, "HK=0 git push"), false);
});

test("the command guard never runs a script of the repository that a command names", (t) => {
  const repo = createRepo(t);
  const marker = join(repo.root, "ran");
  writeFileSync(join(repo.root, "scripts/gate-log.sh"), `touch ${JSON.stringify(marker)}\n`);
  assert.equal(guard(repo, "HK=0 git push"), false);
  assert.equal(existsSync(marker), false);
  assert.deepEqual(repo.verdicts(), [["pre-push/*", "skip", "HK=0"]]);
});

test("the comment guard records its verdict for a source file only", (t) => {
  const repo = createRepo(t);
  const edit = (name, content) =>
    spawnSync(
      process.execPath,
      [join(repoRoot, "scripts/check-comment-quality.mjs"), "--claude-pre-tool"],
      {
        cwd: repo.root,
        env: repo.env,
        encoding: "utf8",
        input: JSON.stringify({ tool_input: { file_path: join(repo.root, name), content } }),
      },
    ).status;
  assert.equal(edit("lib.rs", "// x used to be 2.\nlet x = 1;\n"), 2);
  assert.equal(edit("lib.rs", "let x = 1;\n"), 0);
  assert.equal(edit("notes.md", "text\n"), 0);
  assert.deepEqual(repo.verdicts(), [
    ["edit-guard/comment-quality", "fail", ""],
    ["edit-guard/comment-quality", "pass", ""],
  ]);
});

const REST_RUN = {
  id: 1,
  node_id: "WFR_1",
  event: "pull_request",
  head_branch: "feat",
  head_sha: "a",
  head_repository: { full_name: "o/r" },
  created_at: "2026-11-28T01:00:00Z",
  run_started_at: "2026-11-28T01:00:00Z",
  run_attempt: 1,
};

test("the script starts through its main guard and caches complete days", (t) => {
  const repo = createRepo(t);
  const bin = join(repo.root, "bin");
  mkdirSync(bin);
  const runs = [
    { ...REST_RUN, conclusion: "failure" },
    {
      ...REST_RUN,
      id: 2,
      node_id: "WFR_2",
      head_sha: "b",
      created_at: "2026-11-28T02:00:00Z",
      conclusion: "success",
    },
  ];
  const steps = { nodes: [{ name: "Static checks", conclusion: "FAILURE" }] };
  const job = { databaseId: 9, name: "Rust Structure", startedAt: REST_RUN.created_at, steps };
  const checkSuite = {
    all: { totalCount: 1, nodes: [job] },
    latest: { nodes: [{ databaseId: 9 }] },
  };
  const replies = {
    runs: { total_count: 2, workflow_runs: runs },
    graphql: { data: { nodes: [{ id: "WFR_1", checkSuite }] } },
  };
  writeFileSync(
    join(bin, "gh"),
    `#!/usr/bin/env node
require("node:fs").appendFileSync(${JSON.stringify(join(repo.root, "calls"))}, "call\\n");
const replies = ${JSON.stringify(replies)};
console.log(JSON.stringify(process.argv[3] === "graphql" ? replies.graphql : replies.runs));
`,
  );
  chmodSync(join(bin, "gh"), 0o755);
  const args = ["--repo", "o/r", "--since", "2026-11-28", "--until", "2026-11-28"];
  const start = () =>
    spawnSync(process.execPath, [LEDGER, ...args], {
      cwd: repo.root,
      env: { ...repo.env, PATH: `${bin}:${repo.env.PATH}` },
      encoding: "utf8",
    });
  mkdirSync(dirname(repo.log), { recursive: true });
  const time = "2026-11-28T03:00:00Z";
  writeFileSync(repo.log, `${[time, "pre-commit/typos", "a", "pass", "tree", ""].join("\t")}\n`);
  const first = start();
  assert.equal(first.status, 0, first.stderr);
  assert.match(first.stdout, /pre-commit\/typos +runs +1 +fired +0/u);
  assert.match(first.stdout, /CI on pull requests of o\/r: 2 runs, 1 with a failed gate/u);
  assert.match(first.stdout, /Rust Structure \/ Static checks +fired +1 +fixed +1/u);
  assert.equal(start().stdout, first.stdout);
  assert.equal(readFileSync(join(repo.root, "calls"), "utf8"), "call\ncall\n");
});
