import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import {
  chmodSync,
  cpSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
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
import { parseLog } from "./lib/gate-log.mjs";

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const GUARD = join(repoRoot, ".claude/hooks/pre-bash-guard.py");
const LEDGER = join(repoRoot, "scripts/gate-ledger.mjs");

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
  assert.equal(gateName({ name: "MSRV (1.97)", steps: { nodes: [] } }), "MSRV (1.97) / no step");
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
  t.after(() => rmSync(root, { recursive: true, force: true }));
  mkdirSync(join(root, "scripts"));
  mkdirSync(join(root, "crates/cli"), { recursive: true });
  writeFileSync(join(root, "crates/cli/AGENTS.md"), "");
  for (const name of ["gate-log.sh", "hook-not-run.sh", "hook-tool-hint.sh"])
    cpSync(join(repoRoot, "scripts", name), join(root, "scripts", name));
  const env = { ...process.env };
  for (const name of Object.keys(env)) if (/^(?:GIT_|HK_|GATE_)/u.test(name)) delete env[name];
  const git = (...args) => execFileSync("git", args, { cwd: root, env, encoding: "utf8" }).trim();
  git("init", "--quiet");
  const identity = ["-c", "user.name=T", "-c", "user.email=t@example.invalid"];
  git(...identity, "-c", "commit.gpgsign=false", "commit", "--quiet", "--allow-empty", "-m", "x");
  const log = join(root, ".git/gate-ledger/log.tsv");
  const lines = () => (existsSync(log) ? parseLog(readFileSync(log, "utf8")) : []);
  const verdicts = () => lines().map(({ gate, result, reason }) => [gate, result, reason]);
  return { root, env, git, log, lines, verdicts };
};

// The shell code that hk.pkl puts around the check of each step.
const stepCommand = (gate, check) => {
  const template = /^ {2}"(export GATE_NOT_RUN=.*)"$/mu.exec(
    readFileSync(join(repoRoot, "hk.pkl"), "utf8"),
  )[1];
  return template
    .replaceAll("\\(gate)", gate)
    .replaceAll("\\(check)", check)
    .replaceAll('\\"', '"')
    .replaceAll("\\n", "\n");
};

const runStep = ({ root, env }, check) =>
  spawnSync("sh", ["-o", "errexit", "-c", stepCommand("pre-commit/demo", check)], {
    cwd: root,
    env,
    encoding: "utf8",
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
