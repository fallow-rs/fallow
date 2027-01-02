// The rules of release-validation.yml and of the release.yml jobs that use its
// result. The decision script has its own test,
// scripts/release-validation-plan.test.mjs.

import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { runInNewContext } from "node:vm";

import {
  jobEnvironment,
  jobNeeds,
  parseWorkflow,
  workflowJobs,
  workflowTriggers,
} from "./lib/workflow-policy.mjs";

const read = (file) => {
  const path = `.github/workflows/${file}`;
  return parseWorkflow(readFileSync(path, "utf8"), path);
};
const validation = read("release-validation.yml");
const release = read("release.yml");
const jobs = workflowJobs(validation);
const releaseJobs = workflowJobs(release);

const SIZE_JOBS = ["binary-size", "binary-size-build"];
/** The jobs whose result depends on the day, and not only on the tree. */
const DAY_JOBS = ["similar-code-audit", "skills-contract"];
const REPO = "fallow-rs/fallow";

/** Evaluates a GitHub expression whose operators mean the same in JavaScript. */
const evaluate = (expression, context) => {
  assert.equal(typeof expression, "string", "the expression must exist");
  const source = expression
    .replace(/^\$\{\{([\s\S]*)\}\}$/u, "$1")
    .replaceAll(/\.([\w]+-[\w-]+)/gu, '["$1"]');
  return runInNewContext(source, {
    inputs: {},
    startsWith: (text, prefix) => String(text ?? "").startsWith(prefix),
    cancelled: () => false,
    ...context,
  });
};

const pullRequest = (headRef, headRepo = REPO) => ({
  github: {
    repository: REPO,
    event_name: "pull_request",
    head_ref: headRef,
    event: { pull_request: { head: { repo: { full_name: headRepo } } } },
  },
});

const otherEvent = (eventName, inputs = {}) => ({
  github: { repository: REPO, event_name: eventName, head_ref: "", event: {} },
  inputs,
});

const startedJobs = (context) => {
  const started = new Set(Object.keys(jobs).filter((name) => evaluate(jobs[name].if, context)));
  // GitHub skips a job when any job in its `needs` chain was skipped.
  let changed = true;
  while (changed) {
    changed = false;
    for (const name of started) {
      if (jobNeeds(jobs[name]).some((need) => !started.has(need))) {
        started.delete(name);
        changed = true;
      }
    }
  }
  return [...started].toSorted();
};

const step = (job, name) => {
  const found = job.steps.find((item) => item.name === name);
  assert.ok(found, `step ${name} must exist`);
  return found;
};

test("release validation runs for a release pull request of this repository only", () => {
  const all = Object.keys(jobs).toSorted();
  assert.deepEqual(validation.on.pull_request, { branches: ["main"], paths: ["CHANGELOG.md"] });
  assert.deepEqual(startedJobs(pullRequest("chore/release-v4.4.0")), all);
  assert.deepEqual(startedJobs(pullRequest("fix/changelog")), []);
  assert.deepEqual(startedJobs(pullRequest("chore/release-v4.4.0", "fork/fallow")), []);
  assert.deepEqual(startedJobs(pullRequest("fix/changelog", "fork/fallow")), []);

  // The pull request number keeps a fork with the same branch name out.
  assert.deepEqual(validation.concurrency, {
    group: "release-validation-${{ github.event.pull_request.number || github.run_id }}",
    "cancel-in-progress": true,
  });
});

test("each event starts the release validation jobs that it needs", () => {
  const all = Object.keys(jobs).toSorted();
  assert.deepEqual(startedJobs(otherEvent("schedule")), all);
  assert.deepEqual(startedJobs(otherEvent("workflow_dispatch")), all);
  for (const input of ["ledger", "check_size"]) {
    assert.deepEqual(startedJobs(otherEvent("workflow_dispatch", { [input]: true })), SIZE_JOBS);
  }
  // release.yml calls the workflow from a workflow_dispatch event.
  const call = (dayChecksOnly) =>
    startedJobs(otherEvent("workflow_dispatch", { day_checks_only: dayChecksOnly }));
  assert.deepEqual(call(false), all);
  assert.deepEqual(call(true), DAY_JOBS);
  assert.equal(validation.on.workflow_call.inputs.day_checks_only.default, false);
});

test("release validation runs in full each night", () => {
  assert.deepEqual(validation.on.schedule, [{ cron: "0 5 * * *" }]);
  assert.doesNotMatch(JSON.stringify(jobs), /github\.event\.schedule/u);
});

test("release validation tests the head commit and holds no credential", () => {
  assert.deepEqual(validation.permissions, {});
  assert.ok(!workflowTriggers(validation).includes("pull_request_target"));
  for (const [name, job] of Object.entries(jobs)) {
    assert.deepEqual(job.permissions, { contents: "read" }, name);
    assert.equal(jobEnvironment(job), undefined, name);
    assert.doesNotMatch(JSON.stringify(job), /secrets\.|github\.token|continue-on-error/u, name);
    // A pull request event checks out a test merge by default. The release
    // compares the tree of the head commit.
    const checkouts = job.steps.filter(
      ({ uses, with: input }) => uses?.startsWith("actions/checkout@") && !input.repository,
    );
    assert.equal(checkouts.length, 1, name);
    assert.equal(
      checkouts[0].with.ref,
      "${{ github.event.pull_request.head.sha || github.sha }}",
      name,
    );
  }
});

const runStep = (script, { env = {}, prelude = "" } = {}) => {
  const dir = mkdtempSync(join(tmpdir(), "fallow-validation-policy-"));
  try {
    const output = join(dir, "output");
    const result = spawnSync("bash", ["-e", "-c", `: > "$GITHUB_OUTPUT"\n${prelude}\n${script}`], {
      encoding: "utf8",
      env: { PATH: process.env.PATH, GITHUB_OUTPUT: output, RUNNER_TEMP: "/tmp", ...env },
    });
    return { ...result, output: readFileSync(output, "utf8") };
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
};

test("a release pull request above the size budget fails and uploads the refreshed budgets", () => {
  const job = jobs["binary-size"];
  const { run: script } = step(job, "Combine minimal and default CLI measurements");
  const check = (event, exitCode) =>
    runStep(script, {
      prelude: `node() { echo "args: $*"; case "$*" in *--check) return ${exitCode};; esac; }`,
      env: { GITHUB_EVENT_NAME: event, LEDGER: "" },
    });
  const upload = job.steps.find(({ with: input }) => input?.name === "binary-size");
  const uploads = ({ status, output }, ledger = false) =>
    evaluate(upload.if, {
      inputs: { ledger },
      steps: { combine: { outputs: { refreshed: /refreshed=(\w+)/u.exec(output)?.[1] ?? "" } } },
      success: () => status === 0,
      failure: () => status !== 0,
    });

  const above = check("pull_request", 1);
  assert.equal(above.status, 1, "growth above the budget fails the pull request run");
  assert.match(above.stdout, /--write --update-budgets$/mu);
  assert.match(above.stdout, /^::error file=.*Review each budget change, .*with a reason/mu);
  assert.equal(uploads(above), true);

  for (const [event, exitCode] of [
    ["pull_request", 0],
    ["pull_request", 2],
    ["workflow_dispatch", 1],
    ["schedule", 1],
  ]) {
    const result = check(event, exitCode);
    assert.equal(result.status, exitCode, event);
    assert.doesNotMatch(result.stdout, /^args:.*--update-budgets/mu, event);
    assert.equal(uploads(result), false, event);
  }
  assert.equal(uploads({ status: 0, output: "" }, true), true, "a ledger run uploads");
  assert.equal(uploads({ status: 1, output: "" }, true), false, "a failed ledger run does not");
});

test("the validation plan has read access only and cannot publish", () => {
  const job = releaseJobs["validation-plan"];
  assert.ok(job, "release.yml must have the validation-plan job");
  assert.deepEqual(jobNeeds(job), ["release-context"]);
  assert.deepEqual(job.permissions, { contents: "read", actions: "read" });
  assert.equal(jobEnvironment(job), undefined);
  const secrets = JSON.stringify(job).match(/secrets\.\w+/gu);
  assert.deepEqual(secrets, ["secrets.GITHUB_TOKEN"]);
  const plan = job.steps.find(({ id }) => id === "plan");
  assert.equal(plan.run, 'node scripts/release-validation-plan.mjs --sha "$GITHUB_SHA"');
  assert.match(
    readFileSync("docs/development/release-security.md", "utf8"),
    /^\| `validation-plan` \|/mu,
  );
});

test("the validation plan gives reuse only for a successful plan with a run", () => {
  const { run: script } = step(releaseJobs["validation-plan"], "Decide the validation mode");
  const decide = (outcome, mode, id) =>
    runStep(script, { env: { PLAN_OUTCOME: outcome, PLAN_MODE: mode, PLAN_RUN_ID: id } }).output;
  assert.equal(decide("success", "reuse", "7"), "mode=reuse\nrun-id=7\n");
  for (const values of [
    ["success", "run", ""],
    ["success", "run", "7"],
    ["success", "reuse", ""],
    ["success", "reuse", "x"],
    ["success", "", ""],
    ["failure", "reuse", "7"],
    ["skipped", "", ""],
  ]) {
    assert.equal(decide(...values), "mode=run\nrun-id=\n", values.join("/"));
  }
});

test("the release runs the day checks always and the other checks without proof", () => {
  const job = releaseJobs.validate;
  assert.deepEqual(jobNeeds(job), ["release-context", "validation-plan"]);
  // GitHub skips every later job of a skipped job, so this job must never skip.
  assert.equal(job.if, "${{ !inputs.auth_check }}");
  const callers = Object.values(releaseJobs).filter(
    ({ uses }) => uses === "./.github/workflows/release-validation.yml",
  );
  assert.equal(callers.length, 1, "one call, so no check runs twice");
  const started = (mode) =>
    startedJobs(
      otherEvent("workflow_dispatch", {
        day_checks_only: evaluate(job.with?.day_checks_only, {
          needs: { "validation-plan": { outputs: { mode } } },
        }),
      }),
    );
  assert.deepEqual(started("reuse"), DAY_JOBS);
  for (const mode of ["run", "", "other"]) {
    assert.deepEqual(started(mode), Object.keys(jobs).toSorted(), mode);
  }
});

test("release-verified accepts exactly two validation states", () => {
  const job = releaseJobs["release-verified"];
  // Without a status function, GitHub starts the job only when each need passed.
  assert.equal(job.if, "${{ !inputs.auth_check }}");
  for (const need of ["validation-plan", "validate"]) assert.ok(jobNeeds(job).includes(need), need);

  const { env, run: script } = step(job, "Require the validation of the release tree");
  assert.deepEqual(env, {
    PLAN_MODE: "${{ needs.validation-plan.outputs.mode }}",
    PLAN_RUN_ID: "${{ needs.validation-plan.outputs.run-id }}",
    VALIDATE_RESULT: "${{ needs.validate.result }}",
  });
  const passes = (mode, id, result) =>
    runStep(script, { env: { PLAN_MODE: mode, PLAN_RUN_ID: id, VALIDATE_RESULT: result } })
      .status === 0;
  const accepted = [];
  for (const mode of ["reuse", "run", "", "other"]) {
    for (const id of ["7", ""]) {
      for (const result of ["success", "failure", "cancelled", "skipped", ""]) {
        if (passes(mode, id, result)) accepted.push([mode, id, result]);
      }
    }
  }
  assert.deepEqual(accepted, [
    ["reuse", "7", "success"],
    ["run", "", "success"],
  ]);
});
