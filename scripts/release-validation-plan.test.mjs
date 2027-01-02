import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";

import {
  WORKFLOW_FILE,
  expectedJobNames,
  parseOptions,
  planValidation,
} from "./release-validation-plan.mjs";

const REPO = "fallow-rs/fallow";
const RELEASE_SHA = "a".repeat(40);
const RELEASE_TREE = "1".repeat(40);
const OTHER_TREE = "2".repeat(40);
const WORKFLOW_PATH = `.github/workflows/${WORKFLOW_FILE}`;
const WORKFLOW = `
on: workflow_call
jobs:
  size:
    name: CLI size \${{ matrix.build }}
    strategy:
      matrix:
        build: [minimal, default]
    steps: []
  arm64:
    name: arm64 (\${{ matrix.os }}, \${{ matrix.part }}/2)
    strategy:
      matrix:
        include:
          - { os: macos-15, part: 1 }
          - { os: macos-15, part: 2 }
    steps: []
  audit:
    name: Audit
    steps: []
`;
const JOBS = [
  "Audit",
  "CLI size default",
  "CLI size minimal",
  "arm64 (macos-15, 1/2)",
  "arm64 (macos-15, 2/2)",
];

/** A run with the fields of the REST API that the plan reads. */
const run = (id, overrides = {}) => ({
  id,
  name: "Release Validation",
  path: WORKFLOW_PATH,
  run_attempt: 1,
  event: "pull_request",
  head_branch: "chore/release-v4.4.0",
  head_sha: String(id).padStart(40, "b"),
  head_commit: { tree_id: RELEASE_TREE },
  repository: { full_name: REPO },
  head_repository: { full_name: REPO },
  status: "completed",
  conclusion: "success",
  run_started_at: `2027-01-02T10:${String(id).padStart(2, "0")}:00Z`,
  html_url: `https://github.com/${REPO}/actions/runs/${id}`,
  ...overrides,
});

const jobsOf = (source, change = (job) => job) =>
  JOBS.map((name) =>
    change({
      name,
      status: "completed",
      conclusion: "success",
      run_attempt: source.run_attempt,
      head_sha: source.head_sha,
    }),
  );

const listingOf = (jobs) => ({ total_count: jobs.length, jobs });

/** Changes the one job with this name. */
const changeJob = (name, change) => (job) => (job.name === name ? { ...job, ...change } : job);

/** A fake GitHub API. `jobs` maps a run ID to the job listing of its last attempt. */
const fakeApi = ({ runs = [], jobs = {}, commits = {}, workflow = WORKFLOW, fail } = {}) => {
  const calls = [];
  const byId = new Map(runs.map((item) => [String(item.id), item]));
  return {
    calls,
    async get(path) {
      calls.push(path);
      if (fail?.(path)) throw new Error(`GET ${path} returned HTTP 502`);
      if (path === `repos/${REPO}/actions/workflows/${WORKFLOW_FILE}/runs?per_page=100`) {
        return { total_count: runs.length, workflow_runs: runs };
      }
      if (path === `repos/${REPO}/contents/${WORKFLOW_PATH}?ref=${RELEASE_SHA}`) {
        return { encoding: "base64", content: Buffer.from(workflow).toString("base64") };
      }
      const commit = path.match(/\/git\/commits\/(\w+)$/u)?.[1];
      if (commit) {
        return { tree: { sha: commit === RELEASE_SHA ? RELEASE_TREE : commits[commit] } };
      }
      const [, id, attempt] = path.match(/\/runs\/(\d+)\/attempts\/(\d+)\/jobs\?per_page=100$/u);
      assert.equal(Number(attempt), byId.get(id).run_attempt, "the plan reads the last attempt");
      return jobs[id] ?? listingOf(jobsOf(byId.get(id)));
    },
  };
};

const plan = (setup) => planValidation({ sha: RELEASE_SHA, repo: REPO, api: fakeApi(setup) });

/** Asserts that the release validates again, and that the reason fits. */
const assertRuns = async (setup, pattern) => {
  const result = await plan(setup);
  assert.equal(result.mode, "run", pattern.source);
  assert.equal(result.runId, undefined);
  assert.match([result.reason, ...result.rejected].join("\n"), pattern);
};

test("a complete successful run on the release tree is reused", async () => {
  for (const event of ["pull_request", "workflow_dispatch"]) {
    const result = await plan({ runs: [run(7, { event })] });
    assert.equal(result.mode, "reuse", event);
    assert.equal(result.runId, "7");
  }
});

test("a rerun that turned a failed job green is reused", async () => {
  const rerun = run(7, { run_attempt: 2 });
  assert.equal((await plan({ runs: [rerun] })).mode, "reuse");
});

test("the tree comes from the commit API when the run has no head commit", async () => {
  const bare = run(7, { head_commit: null });
  const same = await plan({ runs: [bare], commits: { [bare.head_sha]: RELEASE_TREE } });
  assert.equal(same.mode, "reuse");
  await assertRuns(
    { runs: [bare], commits: { [bare.head_sha]: OTHER_TREE } },
    /tree 222222222222/u,
  );
  await assertRuns({ runs: [bare] }, /has no tree/u);
});

test("a run that cannot prove the release tree is rejected", async () => {
  const cases = [
    [{ head_commit: { tree_id: OTHER_TREE } }, /tested tree 222222222222/u],
    [{ head_repository: { full_name: "fork/fallow" } }, /head repository is fork\/fallow/u],
    [{ head_repository: null }, /head repository is unknown/u],
    [{ repository: { full_name: "other/fallow" } }, /another repository/u],
    [{ path: ".github/workflows/other.yml" }, /a run of \.github\/workflows\/other\.yml/u],
    [{ path: undefined }, /an unknown workflow/u],
    [{ event: "schedule" }, /event is schedule/u],
    [{ event: "push" }, /event is push/u],
    [{ status: "in_progress", conclusion: null }, /it is in_progress/u],
    [{ conclusion: "failure" }, /ended as failure/u],
    [{ conclusion: "cancelled" }, /ended as cancelled/u],
    [{ conclusion: "new-value" }, /ended as new-value/u],
    [{ conclusion: undefined }, /ended as undefined/u],
    [{ conclusion: "skipped" }, /ran no job/u],
    [{ run_started_at: undefined }, /no start time/u],
  ];
  for (const [change, pattern] of cases) await assertRuns({ runs: [run(7, change)] }, pattern);
  await assertRuns({ runs: [] }, /No complete release-validation\.yml run/u);
});

test("a run whose jobs are not the complete successful set is rejected", async () => {
  const source = run(7, { run_attempt: 2 });
  const all = jobsOf(source);
  const withJob = (change) => listingOf(all.map(changeJob("Audit", change)));
  const cases = [
    [withJob({ conclusion: "skipped" }), /"Audit" is skipped/u],
    [withJob({ conclusion: "cancelled" }), /"Audit" is cancelled/u],
    [withJob({ conclusion: "failure" }), /"Audit" is failure/u],
    [withJob({ conclusion: "neutral" }), /"Audit" is neutral/u],
    [withJob({ status: "queued", conclusion: null }), /"Audit" is queued/u],
    [withJob({ run_attempt: 1 }), /another attempt or commit/u],
    [withJob({ head_sha: "c".repeat(40) }), /another attempt or commit/u],
    [listingOf(all.slice(1)), /no job "Audit"/u],
    [listingOf([...all, { ...all[0], name: "New" }]), /unexpected job "New"/u],
    [listingOf([...all, all[0]]), /two jobs with the same name/u],
    [{ total_count: 101, jobs: all }, /job list is incomplete/u],
    [{}, /job list is incomplete/u],
  ];
  for (const [listing, pattern] of cases) {
    await assertRuns({ runs: [source], jobs: { 7: listing } }, pattern);
  }
});

test("a size-only run proves nothing and does not hide an older complete run", async () => {
  const sizeOnly = run(9, { event: "workflow_dispatch" });
  const jobs = {
    9: listingOf(
      jobsOf(sizeOnly, (job) =>
        job.name.startsWith("CLI size") ? job : { ...job, conclusion: "skipped" },
      ),
    ),
  };
  await assertRuns({ runs: [sizeOnly], jobs }, /No complete/u);
  const result = await plan({ runs: [sizeOnly, run(7)], jobs });
  assert.equal(result.runId, "7");
});

test("the newest attempt on the release tree decides", async () => {
  const failed = run(9, { conclusion: "failure" });
  await assertRuns({ runs: [run(7), failed] }, /Run 9 is the newest run .* ended as failure/u);
  await assertRuns(
    { runs: [run(7), run(9, { status: "queued", conclusion: null })] },
    /it is queued/u,
  );
  // A failed rerun of an older run is newer than the run after it.
  const rerun = run(3, {
    run_attempt: 2,
    conclusion: "failure",
    run_started_at: "2027-01-02T11:00:00Z",
  });
  await assertRuns({ runs: [run(7), rerun] }, /Run 3 is the newest run/u);
  const older = run(3, { conclusion: "failure" });
  assert.equal((await plan({ runs: [older, run(7)] })).runId, "7");
});

test("a run of a fork or of another tree does not hide the proof", async () => {
  const fork = run(9, { conclusion: "failure", head_repository: { full_name: "fork/fallow" } });
  const deletedFork = run(11, {
    head_repository: { full_name: "fork/fallow" },
    head_commit: null,
    head_sha: "d".repeat(40),
  });
  const unstartedFork = run(10, {
    head_repository: { full_name: "fork/fallow" },
    status: "action_required",
    conclusion: null,
    run_started_at: null,
  });
  const otherTree = run(8, { conclusion: "failure", head_commit: { tree_id: OTHER_TREE } });
  const result = await plan({
    runs: [deletedFork, unstartedFork, fork, otherTree, run(7)],
    fail: (path) => path.includes("d".repeat(40)),
  });
  assert.equal(result.mode, "reuse");
  assert.equal(result.runId, "7");
});

test("an API error gives run", async () => {
  for (const part of ["/git/commits/", "/contents/", "/workflows/", "/attempts/"]) {
    await assertRuns(
      { runs: [run(7)], fail: (path) => path.includes(part) },
      /could not be read: GET .* returned HTTP 502/u,
    );
  }
});

test("the expected jobs come from the workflow file", () => {
  assert.deepEqual(expectedJobNames(WORKFLOW), JOBS);
  const job = (text) => `jobs:\n  a:\n    name: ${text}`;
  const refused = [
    ["jobs: {}", /has no jobs/u],
    ["jobs:\n  a:\n    uses: ./x.yml", /no steps/u],
    [job("A ${{ inputs.x }}"), /does not resolve/u],
    [job("A ${{ matrix.x }}"), /does not resolve/u],
    [job("A\n    strategy: { matrix: { x: [1] } }"), /does not resolve/u],
    [job("A\n    strategy: { matrix: { x: [1, 2] } }"), /does not resolve/u],
    [job("A ${{ matrix.x }}\n    strategy: { matrix: { x: '${{ fromJSON(1) }}' } }"), /literal/u],
    [job("A ${{ matrix.x }}\n    strategy: { matrix: '${{ fromJSON(1) }}' }"), /not literal/u],
    [
      job("A ${{ matrix.x }}\n    strategy: { matrix: { x: [1], exclude: [{ x: 1 }] } }"),
      /literal/u,
    ],
    [
      job("A ${{ matrix.x }}\n    strategy: { matrix: { x: [1], include: [{ x: 2 }] } }"),
      /include/u,
    ],
    [job("A ${{ matrix.x }}\n    strategy: { matrix: { x: [] } }"), /empty matrix/u],
    ["jobs:\n  a: { name: A }\n  b: { name: A }", /same name/u],
  ];
  for (const [source, pattern] of refused) {
    assert.throws(() => expectedJobNames(source), pattern, source);
  }
});

test("a workflow file that the plan cannot expand gives run", async () => {
  await assertRuns({ runs: [run(7)], workflow: "jobs: {}" }, /could not be read: .* has no jobs/u);
});

test("the plan expands every job of the real workflow file", () => {
  const names = expectedJobNames(readFileSync(WORKFLOW_PATH, "utf8"));
  for (const name of [
    "CLI size (Linux x86_64 musl)",
    "CLI size default",
    "Windows tests (4/4)",
    "arm64 correctness (macos-15, 2/2)",
    "arm64 NAPI package (ubuntu-24.04-arm)",
    "VS Code target host (darwin-x64)",
    "Zed verification (windows-latest)",
    "Similar-code sidecar dependency audit",
    "Public skills contract",
  ]) {
    assert.ok(names.includes(name), name);
  }
  assert.ok(names.length <= 100, "one API page must hold every job");
});

test("the command line rejects values that the plan cannot use", () => {
  assert.deepEqual(parseOptions(["--sha", RELEASE_SHA], { GITHUB_REPOSITORY: REPO }), {
    sha: RELEASE_SHA,
    repo: REPO,
  });
  assert.throws(() => parseOptions(["--sha", "main"], { GITHUB_REPOSITORY: REPO }), /full commit/u);
  assert.throws(() => parseOptions(["--sha", RELEASE_SHA], {}), /owner\/name/u);
});

test("the executable reads the REST API and writes the step outputs", async (t) => {
  const dir = mkdtempSync(join(tmpdir(), "fallow-validation-plan-"));
  const api = fakeApi({ runs: [run(7)] });
  const server = createServer(async (request, response) => {
    assert.equal(request.headers.authorization, "Bearer test-token");
    response.writeHead(200, { "content-type": "application/json" });
    response.end(JSON.stringify(await api.get(request.url.slice(1))));
  });
  await new Promise((done) => server.listen(0, "127.0.0.1", done));
  t.after(() => {
    server.close();
    rmSync(dir, { recursive: true, force: true });
  });
  const output = join(dir, "output");
  const env = { PATH: process.env.PATH, GITHUB_OUTPUT: output };
  const child = spawn(
    process.execPath,
    ["scripts/release-validation-plan.mjs", "--sha", RELEASE_SHA, "--repo", REPO],
    {
      env: {
        ...env,
        GITHUB_API_URL: `http://127.0.0.1:${server.address().port}`,
        GITHUB_TOKEN: "test-token",
      },
    },
  );
  assert.equal(await new Promise((done) => child.on("close", done)), 0);
  assert.equal(readFileSync(output, "utf8"), "mode=reuse\nrun-id=7\n");

  rmSync(output);
  const withoutToken = spawnSync(
    process.execPath,
    ["scripts/release-validation-plan.mjs", "--sha", RELEASE_SHA, "--repo", REPO],
    { env },
  );
  assert.equal(withoutToken.status, 0);
  assert.equal(readFileSync(output, "utf8"), "mode=run\nrun-id=\n");
});
