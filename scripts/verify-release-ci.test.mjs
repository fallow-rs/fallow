import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

import { parseWorkflow } from "./lib/workflow-policy.mjs";
import { CHANNEL_SKIPS } from "./release-channel.mjs";
import {
  REQUIRED_WORKFLOWS,
  classifyRun,
  errorLines,
  evaluateRuns,
  parseArguments,
  parseRemoteRepo,
  resolveDefaults,
  verifyReleaseCi,
} from "./verify-release-ci.mjs";

const SHA = "a".repeat(40);

const REQUIRED = [
  { name: "CI", file: "ci.yml" },
  { name: "Coverage", file: "coverage.yml" },
];

let nextId = 100;

const run = (
  file,
  { status = "completed", conclusion = "success", event = "push", id, attempt = 1 } = {},
) => ({
  id: id ?? (nextId += 1),
  name: file.replace(/\.yml$/u, ""),
  path: `.github/workflows/${file}`,
  event,
  status,
  conclusion: status === "completed" ? conclusion : null,
  run_attempt: attempt,
  html_url: `https://github.com/o/r/actions/runs/${id ?? nextId}`,
});

const green = () => [run("ci.yml"), run("coverage.yml")];

test("passes when every required workflow succeeded", () => {
  const result = evaluateRuns(green(), { required: REQUIRED });
  assert.equal(result.state, "pass");
  assert.equal(result.passed.length, 2);
});

test("fails when a required workflow failed", () => {
  const runs = [run("ci.yml", { conclusion: "failure" }), run("coverage.yml")];
  const result = evaluateRuns(runs, { required: REQUIRED });
  assert.equal(result.state, "fail");
  assert.deepEqual(
    result.failed.map((entry) => entry.file),
    ["ci.yml"],
  );
  assert.match(
    errorLines(result, SHA)[0],
    /^::error title=Failed CI run::.*gh run rerun \d+ --failed/u,
  );
});

test("a required run that was skipped does not count as a pass", () => {
  const runs = [run("ci.yml", { conclusion: "skipped" }), run("coverage.yml")];
  assert.equal(evaluateRuns(runs, { required: REQUIRED }).state, "fail");
});

test("fails on a missing required run and prints the dispatch command", () => {
  const result = evaluateRuns([run("ci.yml")], { required: REQUIRED });
  assert.equal(result.state, "fail");
  assert.deepEqual(result.missing, [REQUIRED[1]]);
  assert.match(errorLines(result, SHA)[0], /gh workflow run coverage\.yml --ref main/u);
});

test("a missing run without workflow_dispatch gets a push hint, not a dispatch command", () => {
  const required = [{ name: "CI", file: "ci.yml", dispatchable: false }];
  const [line] = errorLines(evaluateRuns([], { required }), SHA);
  assert.doesNotMatch(line, /gh workflow run/u);
  assert.match(line, /no workflow_dispatch trigger\. Push a new commit to main/u);
});

test("waits for a missing run during the grace period", () => {
  assert.equal(
    evaluateRuns([run("ci.yml")], { required: REQUIRED, allowMissing: true }).state,
    "wait",
  );
});

test("waits while a required run is queued or in progress", () => {
  for (const status of ["queued", "in_progress", "waiting"]) {
    const runs = [run("ci.yml", { status }), run("coverage.yml")];
    assert.equal(evaluateRuns(runs, { required: REQUIRED }).state, "wait", status);
  }
});

test("a newer separate run replaces an older failed run", () => {
  const runs = [
    run("ci.yml", { id: 1, conclusion: "failure" }),
    run("ci.yml", { id: 2, event: "workflow_dispatch" }),
    run("coverage.yml"),
  ];
  assert.equal(evaluateRuns(runs, { required: REQUIRED }).state, "pass");
});

test("fails when a non-required push run failed", () => {
  const runs = [...green(), run("test-action.yml", { conclusion: "failure" })];
  const result = evaluateRuns(runs, { required: REQUIRED });
  assert.equal(result.state, "fail");
  assert.equal(result.failed[0].required, false);
});

test("a non-required run may be skipped or neutral", () => {
  const runs = [
    ...green(),
    run("test-action.yml", { conclusion: "skipped" }),
    run("branch-coverage.yml", { conclusion: "neutral" }),
  ];
  assert.equal(evaluateRuns(runs, { required: REQUIRED }).state, "pass");
});

test("a queued nightly benchmark run does not replace the release push run", () => {
  const required = [...REQUIRED, { name: "Benchmarks", file: "bench.yml" }];
  const runs = [
    ...green(),
    run("bench.yml"),
    run("bench.yml", { event: "schedule", status: "queued" }),
  ];
  assert.equal(evaluateRuns(runs, { required }).state, "pass");
});

test("ignores pull request runs and the release workflows", () => {
  const runs = [
    ...green(),
    run("bench.yml", { event: "pull_request", conclusion: "failure" }),
    run("release.yml", { event: "workflow_dispatch", conclusion: "failure" }),
    run("release-published.yml", { event: "release", conclusion: "failure" }),
    run("release-instrument.yml", { event: "workflow_dispatch", conclusion: "failure" }),
  ];
  assert.equal(evaluateRuns(runs, { required: REQUIRED }).state, "pass");
});

test("classifies cancelled and timed out runs as failures", () => {
  for (const conclusion of ["cancelled", "timed_out", "action_required", "startup_failure"]) {
    assert.equal(classifyRun(run("x.yml", { conclusion }), false), "fail", conclusion);
  }
});

test("parseArguments rejects a short SHA and reads the timeout", () => {
  assert.throws(() => parseArguments(["--sha", "abc", "--repo", "o/r"]), /40-character/u);
  const options = parseArguments(["--sha", SHA, "--repo", "o/r", "--timeout-minutes", "1"]);
  assert.equal(options.timeoutMinutes, 1);
  assert.equal(options.pollSeconds, 60);
});

test("verifyReleaseCi polls until pending runs finish", async (t) => {
  const responses = [
    [run("ci.yml", { id: 1, status: "in_progress" }), run("coverage.yml", { id: 2 })],
    [run("ci.yml", { id: 1 }), run("coverage.yml", { id: 2 })],
  ];
  t.mock.method(globalThis, "fetch", async () => {
    const workflowRuns = responses.shift();
    return {
      ok: true,
      json: async () => ({ total_count: workflowRuns.length, workflow_runs: workflowRuns }),
    };
  });
  let clock = 0;
  const waits = [];
  const code = await verifyReleaseCi(
    { sha: SHA, repo: "o/r", timeoutMinutes: 10, pollSeconds: 60, missingGraceMinutes: 0 },
    {
      token: "t",
      now: () => clock,
      wait: async (ms) => {
        waits.push(ms);
        clock += ms;
      },
      log: () => {},
    },
  );
  // Missing workflows from the full REQUIRED list fail the gate after the wait.
  assert.equal(code, 1);
  assert.deepEqual(waits, [60_000]);
});

test("verifyReleaseCi times out while a run stays queued", async (t) => {
  t.mock.method(globalThis, "fetch", async () => ({
    ok: true,
    json: async () => ({
      total_count: 1,
      workflow_runs: [run("ci.yml", { id: 1, status: "queued" })],
    }),
  }));
  let clock = 0;
  const lines = [];
  const code = await verifyReleaseCi(
    { sha: SHA, repo: "o/r", timeoutMinutes: 3, pollSeconds: 60, missingGraceMinutes: 0 },
    {
      token: "t",
      now: () => clock,
      wait: async (ms) => {
        clock += ms;
      },
      log: (line) => lines.push(line),
    },
  );
  assert.equal(code, 1);
  assert.ok(lines.some((line) => line.startsWith("::error::Timed out after 3 min")));
});

// Local defaults: a maintainer runs the gate from a checkout with gh logged in.

test("parseRemoteRepo reads owner/name from GitHub remote URLs", () => {
  for (const url of [
    "git@github.com:fallow-rs/fallow.git",
    "https://github.com/fallow-rs/fallow.git",
    "https://github.com/fallow-rs/fallow",
    "ssh://git@github.com/fallow-rs/fallow.git",
  ]) {
    assert.equal(parseRemoteRepo(url), "fallow-rs/fallow", url);
  }
  assert.equal(parseRemoteRepo("https://gitlab.com/fallow-rs/fallow.git"), null);
  assert.equal(parseRemoteRepo(""), null);
});

const fakeRun = (replies) => {
  const calls = [];
  const exec = (command, args) => {
    calls.push([command, ...args].join(" "));
    return replies[[command, ...args].join(" ")] ?? { status: 1, stdout: "" };
  };
  return { exec, calls };
};

test("resolveDefaults reads the gh token and the origin remote when run locally", () => {
  const { exec, calls } = fakeRun({
    "gh auth token": { status: 0, stdout: "gho_local\n" },
    "git remote get-url origin": { status: 0, stdout: "git@github.com:fallow-rs/fallow.git\n" },
  });
  assert.deepEqual(resolveDefaults({ env: {}, run: exec }), {
    token: "gho_local",
    repo: "fallow-rs/fallow",
  });
  assert.deepEqual(calls, ["gh auth token", "git remote get-url origin"]);
});

test("resolveDefaults prefers the environment over gh and git", () => {
  const { exec, calls } = fakeRun({});
  assert.deepEqual(
    resolveDefaults({ env: { GH_TOKEN: "env", GITHUB_REPOSITORY: "o/r" }, run: exec }),
    {
      token: "env",
      repo: "o/r",
    },
  );
  assert.deepEqual(calls, []);
});

test("resolveDefaults in GitHub Actions never calls gh or git", () => {
  const { exec, calls } = fakeRun({
    "gh auth token": { status: 0, stdout: "gho_local\n" },
    "git remote get-url origin": { status: 0, stdout: "git@github.com:o/r.git\n" },
  });
  assert.deepEqual(resolveDefaults({ env: { GITHUB_ACTIONS: "true" }, run: exec }), {
    token: undefined,
    repo: undefined,
  });
  assert.deepEqual(calls, []);
});

test("parseArguments reads --dispatch-missing and uses the default repo", () => {
  const options = parseArguments(["--sha", SHA, "--dispatch-missing"], { repo: "o/r" });
  assert.equal(options.dispatchMissing, true);
  assert.equal(options.repo, "o/r");
  assert.equal(parseArguments(["--sha", SHA], { repo: "o/r" }).dispatchMissing, false);
  assert.equal(parseArguments(["--sha", SHA, "--repo", "x/y"], { repo: "o/r" }).repo, "x/y");
});

test("parseArguments reads --no-wait only together with --dispatch-missing", () => {
  const parse = (...flags) => parseArguments(["--sha", SHA, ...flags], { repo: "o/r" });
  assert.equal(parse("--dispatch-missing", "--no-wait").noWait, true);
  assert.equal(parse("--dispatch-missing").noWait, false);
  assert.throws(() => parse("--no-wait"), /--no-wait needs --dispatch-missing/u);
});

/** Runs the gate against a scripted list of run lists, one per poll. */
const runGate = async (
  t,
  responses,
  {
    dispatchMissing = true,
    noWait = false,
    mainSha = SHA,
    readMainSha = async () => mainSha,
    required,
  } = {},
) => {
  t.mock.method(globalThis, "fetch", async () => {
    const workflowRuns = responses.length > 1 ? responses.shift() : responses[0];
    return {
      ok: true,
      json: async () => ({ total_count: workflowRuns.length, workflow_runs: workflowRuns }),
    };
  });
  let clock = 0;
  const dispatched = [];
  const lines = [];
  const code = await verifyReleaseCi(
    {
      sha: SHA,
      repo: "o/r",
      timeoutMinutes: 30,
      pollSeconds: 60,
      missingGraceMinutes: 2,
      dispatchMissing,
      noWait,
    },
    {
      token: "t",
      required,
      now: () => clock,
      wait: async (ms) => {
        clock += ms;
      },
      log: (line) => lines.push(line),
      readMainSha,
      dispatch: (workflow) => {
        dispatched.push(workflow.file);
        return { ok: true };
      },
    },
  );
  return { code, dispatched, lines, minutes: clock / 60_000 };
};

test("--dispatch-missing starts each missing workflow once and then waits for it", async (t) => {
  const required = [
    { name: "CI", file: "ci.yml", dispatchable: false },
    { name: "Benchmarks", file: "bench.yml" },
  ];
  const ci = run("ci.yml", { id: 1 });
  const { code, dispatched, lines } = await runGate(
    t,
    [[ci], [ci], [ci], [ci], [ci, run("bench.yml", { id: 2, event: "workflow_dispatch" })]],
    { required },
  );
  assert.equal(code, 0, lines.join("\n"));
  assert.deepEqual(dispatched, ["bench.yml"]);
  assert.ok(lines.some((line) => line.includes("gh workflow run bench.yml --ref main")));
});

test("--dispatch-missing refuses to start runs when main is not the release commit", async (t) => {
  const required = [{ name: "Benchmarks", file: "bench.yml" }];
  const { code, dispatched, lines } = await runGate(t, [[]], {
    required,
    mainSha: "b".repeat(40),
  });
  assert.equal(code, 1);
  assert.deepEqual(dispatched, []);
  assert.ok(
    lines.some((line) => /main is at b{12}/u.test(line)),
    lines.join("\n"),
  );
});

test("--dispatch-missing does not start runs when a missing workflow cannot be dispatched", async (t) => {
  const required = [
    { name: "CI", file: "ci.yml", dispatchable: false },
    { name: "Benchmarks", file: "bench.yml" },
  ];
  const { code, dispatched, lines } = await runGate(t, [[]], { required });
  assert.equal(code, 1);
  assert.deepEqual(dispatched, []);
  assert.ok(lines.some((line) => line.includes("Missing CI run::CI (ci.yml)")));
});

test("--dispatch-missing starts nothing while another run failed", async (t) => {
  const required = [
    { name: "CI", file: "ci.yml" },
    { name: "Benchmarks", file: "bench.yml" },
  ];
  const { code, dispatched } = await runGate(t, [[run("ci.yml", { conclusion: "failure" })]], {
    required,
  });
  assert.equal(code, 1);
  assert.deepEqual(dispatched, []);
});

const NO_WAIT_REQUIRED = [
  { name: "CI", file: "ci.yml", dispatchable: false },
  { name: "Benchmarks", file: "bench.yml" },
  { name: "Coverage", file: "coverage.yml" },
];

test("--no-wait starts each missing workflow once after the grace period and exits 0", async (t) => {
  const ci = run("ci.yml", { id: 1, status: "in_progress" });
  const { code, dispatched, lines, minutes } = await runGate(t, [[ci]], {
    noWait: true,
    required: NO_WAIT_REQUIRED,
  });
  assert.equal(code, 0, lines.join("\n"));
  assert.deepEqual(dispatched, ["bench.yml", "coverage.yml"]);
  assert.equal(minutes, 2, "the run ends with the grace period");
});

test("--no-wait exits 0 at once when each required workflow has a run", async (t) => {
  const runs = NO_WAIT_REQUIRED.map(({ file }) => run(file, { status: "queued" }));
  const { code, dispatched, minutes } = await runGate(t, [runs], {
    noWait: true,
    required: NO_WAIT_REQUIRED,
  });
  assert.equal(code, 0);
  assert.deepEqual(dispatched, []);
  assert.equal(minutes, 0);
});

test("--no-wait gives a late push run the grace period and does not start it again", async (t) => {
  const runs = NO_WAIT_REQUIRED.map(({ file }) => run(file, { status: "queued" }));
  const { code, dispatched, minutes } = await runGate(t, [[], runs], {
    noWait: true,
    required: NO_WAIT_REQUIRED,
  });
  assert.equal(code, 0);
  assert.deepEqual(dispatched, []);
  assert.equal(minutes, 1);
});

test("--no-wait fails when a missing workflow cannot be dispatched", async (t) => {
  const pending = run("bench.yml", { status: "in_progress" });
  const { code, dispatched, lines } = await runGate(t, [[pending]], {
    noWait: true,
    required: NO_WAIT_REQUIRED,
  });
  assert.equal(code, 1);
  assert.deepEqual(dispatched, []);
  assert.ok(lines.some((line) => line.includes("Missing CI run::CI (ci.yml)")));
});

test("--no-wait fails when a run already failed or main moved", async (t) => {
  const failed = await runGate(t, [[run("ci.yml", { conclusion: "failure" })]], {
    noWait: true,
    required: NO_WAIT_REQUIRED,
  });
  assert.equal(failed.code, 1);
  assert.deepEqual(failed.dispatched, []);

  const moved = await runGate(t, [[run("ci.yml")]], {
    noWait: true,
    required: NO_WAIT_REQUIRED,
    mainSha: "b".repeat(40),
  });
  assert.equal(moved.code, 1);
  assert.deepEqual(moved.dispatched, []);
});

test("--no-wait reads main also when no run is missing", async (t) => {
  for (const status of ["queued", "completed"]) {
    const runs = NO_WAIT_REQUIRED.map(({ file }) => run(file, { status }));
    const gate = (options) =>
      runGate(t, [runs], { noWait: true, required: NO_WAIT_REQUIRED, ...options });

    assert.equal((await gate({ mainSha: SHA })).code, 0, status);

    const moved = await gate({ mainSha: "b".repeat(40) });
    assert.equal(moved.code, 1, status);
    assert.ok(
      moved.lines.some((line) => /main is at b{12}/u.test(line)),
      moved.lines.join("\n"),
    );

    const unreadable = await gate({
      readMainSha: async () => {
        throw new Error("HTTP 502");
      },
    });
    assert.equal(unreadable.code, 1, status);
  }
});

test("without --no-wait, the gate does not read main when no run is missing", async (t) => {
  const runs = NO_WAIT_REQUIRED.map(({ file }) => run(file));
  const { code } = await runGate(t, [runs], {
    required: NO_WAIT_REQUIRED,
    readMainSha: async () => assert.fail("main was read"),
  });
  assert.equal(code, 0);
});

// Policy checks on the real workflow files. The release gate is the only
// barrier between a red release commit and a published release, so these
// tests fail when an edit weakens it.

const WORKFLOWS = new URL("../.github/workflows/", import.meta.url);
const readWorkflowFile = (file) => readFileSync(new URL(file, WORKFLOWS), "utf8");

/** Returns the top-level `on:` block of a workflow. */
const triggerBlock = (source) => {
  const match = /^on:\n((?:[ #].*\n|\n)*)/mu.exec(source);
  return match?.[1] ?? "";
};

/** Returns the text of each job, keyed by job id. */
const jobBlocks = (source) => {
  const jobs = new Map();
  const body = source.slice(source.indexOf("\njobs:\n") + "\njobs:\n".length);
  // A comment above the first job is a part without a job key. Skip it.
  const parts = body.split(/^ {2}(?=[\w-]+:\s*$)/mu).filter((part) => /^[\w-]+:\s*\n/u.test(part));
  for (const part of parts) jobs.set(part.slice(0, part.indexOf(":")), part);
  return jobs;
};

const needsOf = (job) => {
  const match = /^ {4}needs:\s*(.+)$/mu.exec(job);
  if (match === null) return [];
  return match[1]
    .replace(/[[\]]/gu, "")
    .split(",")
    .map((name) => name.trim())
    .filter((name) => name !== "");
};

test("each required workflow exists, runs on push to main, and has the right dispatch flag", () => {
  for (const workflow of REQUIRED_WORKFLOWS) {
    assert.ok(existsSync(new URL(workflow.file, WORKFLOWS)), `${workflow.file} does not exist`);
    const triggers = triggerBlock(readWorkflowFile(workflow.file));
    const push = /^ {2}push:\n((?: {4}.*\n)*)/mu.exec(triggers);
    assert.ok(push, `${workflow.file} has no push trigger`);
    assert.match(push[1], /branches:.*\bmain\b/u, `${workflow.file} push does not target main`);
    const dispatchable = /^ {2}workflow_dispatch:/mu.test(triggers);
    assert.equal(
      workflow.dispatchable !== false,
      dispatchable,
      `${workflow.file}: dispatchable flag does not match its workflow_dispatch trigger`,
    );
  }
});

/** A job runs in every release, or only in the channel that does not skip it. */
const allowedConditions = (name) => {
  if (name === "release-ready") return ["${{ !cancelled() && !inputs.auth_check }}"];
  for (const [skipping, channel] of [
    ["rc", "stable"],
    ["stable", "rc"],
  ]) {
    if (CHANNEL_SKIPS[skipping].includes(name)) {
      return [
        `\${{ !inputs.auth_check && needs.release-context.outputs.channel == '${channel}' }}`,
      ];
    }
  }
  return ["${{ !inputs.auth_check }}"];
};

const assertReleaseJobsGated = (jobs) => {
  // A job is safe when it is release-context, or when it needs at least one
  // job and every needed job is safe. The path set stops a cycle. The
  // release-approval job only holds the maintainer review: it runs no code
  // and holds no token, so it is safe without release-context. A job that
  // needs only release-approval is not safe, because the review can come
  // before the checks of release-context pass.
  const reachesContext = (name, path = new Set()) => {
    if (name === "release-context") return true;
    if (path.has(name)) return false;
    const job = jobs.get(name);
    assert.ok(job, `release.yml needs an unknown job: ${name}`);
    const needs = needsOf(job).filter((need) => need !== "release-approval");
    const next = new Set(path).add(name);
    return needs.length > 0 && needs.every((need) => reachesContext(need, next));
  };
  for (const [name, job] of jobs) {
    if (name === "release-approval") {
      assert.match(job, /^ {4}environment: release-approval$/mu);
      assert.match(job, /^ {4}permissions: \{\}$/mu);
      assert.deepEqual(needsOf(job), []);
      assert.doesNotMatch(job, /uses:|secrets\./u);
      continue;
    }
    if (name === "publisher-auth-check") {
      assert.match(job, /^ {4}if: inputs.auth_check && github.ref == 'refs\/heads\/main'$/mu);
      assert.match(job, /^ {4}environment: release$/mu);
      assert.deepEqual(needsOf(job), ["release-approval"]);
      const permissions = /^ {4}permissions:\n((?: {6}.*\n)*)/mu.exec(job)?.[1];
      assert.deepEqual(
        permissions
          ?.trim()
          .split("\n")
          .map((line) => line.trim()),
        ["contents: read", "id-token: write"],
      );
      const commands = [...job.matchAll(/^ +run: (.+)$/gmu)].map((match) => match[1]);
      assert.deepEqual(commands, ["node .github/scripts/publisher-auth-check.mjs"]);
      const actions = [...job.matchAll(/^ +(?:- )?uses: (\S+)/gmu)].map((match) => match[1]);
      assert.equal(actions.length, 2);
      assert.match(actions[0], /^actions\/checkout@[a-f0-9]{40}$/u);
      assert.match(actions[1], /^actions\/setup-node@[a-f0-9]{40}$/u);
      assert.match(job, /ref: \$\{\{ github.sha \}\}/u);
      assert.match(job, /persist-credentials: false/u);
      assert.match(job, /sparse-checkout: .github\/scripts\/publisher-auth-check.mjs/u);
      assert.doesNotMatch(
        job,
        /secrets\.|\b(?:npm|npx|cargo|publish|stage|upload-artifact|download-artifact)\b/u,
      );
      continue;
    }
    assert.ok(allowedConditions(name).includes(/^ {4}if: (.*)$/mu.exec(job)?.[1]), name);
    assert.ok(reachesContext(name), `job ${name} can start before release-context passes`);
  }
};

const CI_GATE_COMMAND =
  /^node scripts\/verify-release-ci\.mjs --sha "\$GITHUB_SHA" --timeout-minutes (\d+)$/u;

/**
 * Requires that the release-ci job always runs the gate and fails with it.
 * The whole command must match, so the gate cannot get `--no-wait` or
 * `|| true`.
 */
const assertCiGateAlwaysRuns = (job) => {
  assert.equal(job.if, "${{ !inputs.auth_check }}", "release-ci must run in every release");
  assert.ok(!("continue-on-error" in job), "release-ci must not be optional");
  for (const step of job.steps) {
    const name = step.name ?? step.uses;
    assert.ok(!("if" in step), `the release-ci step '${name}' must not have a condition`);
    assert.ok(!("continue-on-error" in step), `the release-ci step '${name}' must not be optional`);
  }
  const gates = job.steps.filter((step) => CI_GATE_COMMAND.test(String(step.run ?? "").trim()));
  assert.equal(gates.length, 1, "release-ci does not run the CI gate on $GITHUB_SHA");
  const [, gateTimeout] = CI_GATE_COMMAND.exec(gates[0].run.trim());
  assert.ok(
    Number(job["timeout-minutes"]) > Number(gateTimeout),
    "the release-ci timeout must be longer than the gate timeout",
  );
};

const releaseCiJob = () =>
  parseWorkflow(readWorkflowFile("release.yml"), "release.yml").jobs["release-ci"];

test("release.yml runs the CI gate in the release-ci job", () => {
  const jobs = jobBlocks(readWorkflowFile("release.yml"));
  const ci = jobs.get("release-ci");
  assert.ok(ci, "release.yml has no release-ci job");
  for (const [name, job] of jobs) {
    if (name !== "release-ci") assert.doesNotMatch(job, /verify-release-ci\.mjs/u, name);
  }

  assertCiGateAlwaysRuns(releaseCiJob());
  assert.match(ci, /^ {6}actions: read$/mu, "release-ci lacks actions: read");
  assert.match(ci, /GITHUB_TOKEN: \$\{\{ secrets\.GITHUB_TOKEN \}\}/u);

  assertReleaseJobsGated(jobs);
});

test("the CI gate policy rejects a release-ci job that can skip or ignore the gate", () => {
  const gateStep = (job) =>
    job.steps.find((step) => String(step.run).includes("verify-release-ci"));
  const condition = /must not have a condition/u;
  const optional = /must not be optional/u;
  const everyRelease = /must run in every release/u;
  const noGate = /does not run the CI gate/u;

  for (const [label, mutate, message] of [
    ["gate step if", (job) => (gateStep(job).if = "inputs.pgo"), condition],
    ["setup step if", (job) => (job.steps[0].if = "${{ always() }}"), condition],
    [
      "narrower job if",
      (job) => (job.if = "${{ !inputs.auth_check && inputs.pgo }}"),
      everyRelease,
    ],
    ["no job if", (job) => delete job.if, everyRelease],
    ["optional job", (job) => (job["continue-on-error"] = true), optional],
    ["optional gate step", (job) => (gateStep(job)["continue-on-error"] = true), optional],
    ["optional setup step", (job) => (job.steps[1]["continue-on-error"] = true), optional],
    ["ignored exit code", (job) => (gateStep(job).run += " || true"), noGate],
    ["no wait", (job) => (gateStep(job).run += " --dispatch-missing --no-wait"), noGate],
    ["short job timeout", (job) => (job["timeout-minutes"] = 150), /must be longer/u],
  ]) {
    const job = releaseCiJob();
    mutate(job);
    assert.throws(() => assertCiGateAlwaysRuns(job), message, label);
  }
});

test("release CI gate exception rejects unsafe diagnostic and normal jobs", () => {
  const jobs = jobBlocks(readWorkflowFile("release.yml"));
  const auth = jobs.get("publisher-auth-check");
  assert.ok(auth);
  for (const [before, after] of [
    ["if: inputs.auth_check && github.ref == 'refs/heads/main'", "if: true"],
    ["environment: release", "environment: other"],
    ["contents: read", "contents: write"],
    ["node .github/scripts/publisher-auth-check.mjs", "npm publish"],
    [
      "sparse-checkout: .github/scripts/publisher-auth-check.mjs",
      "sparse-checkout: .github/scripts/other.mjs",
    ],
  ]) {
    assert.ok(auth.includes(before));
    const changed = new Map(jobs).set("publisher-auth-check", auth.replace(before, after));
    assert.throws(() => assertReleaseJobsGated(changed));
  }
  const publish = jobs.get("npm-publish");
  assert.ok(publish);
  for (const changed of [
    publish.replace("if: ${{ !inputs.auth_check }}", "if: true"),
    publish.replace(/^ {4}needs:.*\n/mu, ""),
  ])
    assert.throws(() => assertReleaseJobsGated(new Map(jobs).set("npm-publish", changed)));
  assert.throws(() =>
    assertReleaseJobsGated(
      new Map(jobs).set("other-root", "other-root:\n    if: ${{ !inputs.auth_check }}\n"),
    ),
  );
  assertReleaseJobsGated(jobs);
});

const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");

const runScriptWithoutToken = (extraEnv, path = process.env.PATH) => {
  const env = { ...process.env, ...extraEnv, PATH: path };
  delete env.GITHUB_TOKEN;
  delete env.GH_TOKEN;
  if (extraEnv.GITHUB_ACTIONS === undefined) delete env.GITHUB_ACTIONS;
  // The token check comes first, so this run cannot reach the GitHub API.
  return spawnSync(
    process.execPath,
    ["scripts/verify-release-ci.mjs", "--sha", SHA, "--timeout-minutes", "150"],
    { cwd: REPO_ROOT, encoding: "utf8", env },
  );
};

test("node scripts/verify-release-ci.mjs in GitHub Actions rejects a run without a token", () => {
  const result = runScriptWithoutToken({ GITHUB_ACTIONS: "true" });
  assert.equal(result.status, 1, result.stderr);
  assert.equal(result.stdout, "::error::set GITHUB_TOKEN or GH_TOKEN\n");
});
