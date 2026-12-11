import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";

import { WORKFLOW_FILE, parseOptions, planPgo, releaseBranch } from "./pgo-release-plan.mjs";

const REPO = "fallow-rs/fallow";
const TAG = "v3.58.0";
const BRANCH = releaseBranch(TAG);
const RELEASE_SHA = "a".repeat(40);
const RELEASE_TREE = "1".repeat(40);
const OTHER_TREE = "2".repeat(40);
const TARGETS = ["x86_64-unknown-linux-gnu", "aarch64-apple-darwin"];
const RUNS_PATH = `repos/${REPO}/actions/workflows/${WORKFLOW_FILE}/runs?branch=${encodeURIComponent(BRANCH)}&per_page=100`;

const run = (id, overrides = {}) => ({
  id,
  event: "pull_request",
  head_branch: BRANCH,
  head_sha: String(id).padStart(40, "b"),
  head_commit: { tree_id: RELEASE_TREE },
  head_repository: { full_name: REPO },
  path: `.github/workflows/${WORKFLOW_FILE}`,
  status: "completed",
  conclusion: "success",
  created_at: `2026-12-11T10:${String(id).padStart(2, "0")}:00Z`,
  html_url: `https://github.com/${REPO}/actions/runs/${id}`,
  ...overrides,
});

const profiles = (targets = TARGETS, extra = {}) => ({
  artifacts: targets.map((target) => ({ name: `pgo-profile-${target}`, expired: false, ...extra })),
});

/**
 * A fake GitHub API. `runs` is a list of run lists: each poll reads the next
 * list, and the last list repeats.
 */
const fakeApi = ({ runs = [[]], artifacts = {}, commits = {}, fail } = {}) => {
  const calls = [];
  let poll = 0;
  return {
    calls,
    async get(path) {
      calls.push(path);
      if (fail?.(path)) throw new Error(`GET ${path} returned HTTP 502`);
      if (path === RUNS_PATH) {
        const list = runs[Math.min(poll, runs.length - 1)];
        poll += 1;
        return { workflow_runs: list };
      }
      const commit = path.match(/^repos\/[^/]+\/[^/]+\/git\/commits\/(\w+)$/u)?.[1];
      if (commit) {
        if (commit === RELEASE_SHA) return { tree: { sha: RELEASE_TREE } };
        return { tree: { sha: commits[commit] } };
      }
      const runId = path.match(/\/actions\/runs\/(\d+)\/artifacts/u)?.[1];
      if (runId) return artifacts[runId] ?? { artifacts: [] };
      throw new Error(`unexpected path ${path}`);
    },
  };
};

const fakeClock = () => {
  let now = 0;
  const sleeps = [];
  return {
    sleeps,
    now: () => now,
    sleep: async (ms) => {
      sleeps.push(ms);
      now += ms;
    },
  };
};

const plan = (api, overrides = {}) =>
  planPgo({
    pgo: true,
    tag: TAG,
    sha: RELEASE_SHA,
    repo: REPO,
    targets: TARGETS,
    api,
    clock: overrides.clock ?? fakeClock(),
    waitMs: 75 * 60_000,
    pollMs: 60_000,
    ...overrides,
  });

test("the pgo input false turns PGO off without an API call", async () => {
  const api = fakeApi();
  assert.deepEqual(await plan(api, { pgo: false }), {
    mode: "off",
    reason: "The `pgo` input is false.",
  });
  assert.deepEqual(api.calls, []);
});

test("a successful run of the release tree with every profile is reused", async () => {
  const api = fakeApi({ runs: [[run(7)]], artifacts: { 7: profiles() } });
  const result = await plan(api);
  assert.equal(result.mode, "reuse");
  assert.equal(result.runId, "7");
  assert.equal(result.runUrl, `https://github.com/${REPO}/actions/runs/7`);
});

test("a manual run on the release branch is reused", async () => {
  const api = fakeApi({
    runs: [[run(7, { event: "workflow_dispatch" })]],
    artifacts: { 7: profiles() },
  });
  assert.equal((await plan(api)).runId, "7");
});

test("the newest successful run of the release tree wins", async () => {
  const api = fakeApi({
    runs: [[run(3), run(9), run(5, { head_commit: { tree_id: OTHER_TREE } })]],
    artifacts: { 3: profiles(), 9: profiles() },
  });
  assert.equal((await plan(api)).runId, "9");
});

test("a run of another tree, branch, event or repository is never reused", async () => {
  const foreign = [
    run(1, { head_commit: { tree_id: OTHER_TREE } }),
    run(2, { head_branch: "chore/release-v3.57.0" }),
    run(3, { event: "push" }),
    run(4, { event: "pull_request_target" }),
    run(5, { head_repository: { full_name: "someone/fallow" } }),
    run(6, { head_repository: null }),
    run(8, { path: ".github/workflows/other.yml" }),
  ];
  const artifacts = Object.fromEntries(foreign.map((r) => [r.id, profiles()]));
  const result = await plan(fakeApi({ runs: [foreign], artifacts }));
  assert.equal(result.mode, "train");
  assert.match(result.reason, /trained tree 111111111111 of the release commit/u);
});

test("the tree comes from the commit API when the run has no head commit", async () => {
  const sha = "c".repeat(40);
  const api = fakeApi({
    runs: [[run(7, { head_sha: sha, head_commit: null })]],
    artifacts: { 7: profiles() },
    commits: { [sha]: RELEASE_TREE },
  });
  assert.equal((await plan(api)).mode, "reuse");
  assert.ok(api.calls.includes(`repos/${REPO}/git/commits/${sha}`));
});

test("a run without a profile for every target is not reused", async () => {
  const missing = await plan(
    fakeApi({ runs: [[run(7)]], artifacts: { 7: profiles(TARGETS.slice(0, 1)) } }),
  );
  assert.equal(missing.mode, "train");
  assert.match(missing.reason, /run 7 has no profile for aarch64-apple-darwin/u);

  const expired = await plan(
    fakeApi({ runs: [[run(7)]], artifacts: { 7: profiles(TARGETS, { expired: true }) } }),
  );
  assert.equal(expired.mode, "train");
});

test("a failed or cancelled run of the release tree gives train", async () => {
  for (const conclusion of ["failure", "cancelled", "skipped"]) {
    const result = await plan(fakeApi({ runs: [[run(7, { conclusion })]] }));
    assert.equal(result.mode, "train", conclusion);
    assert.match(result.reason, new RegExp(`run 7 ended as ${conclusion}`, "u"));
  }
});

test("no run for the release branch gives train", async () => {
  const result = await plan(fakeApi());
  assert.equal(result.mode, "train");
  assert.equal(result.reason, `No ${WORKFLOW_FILE} run exists for ${BRANCH}.`);
});

test("the plan waits for a running run of the release tree and then reuses it", async () => {
  const clock = fakeClock();
  const api = fakeApi({
    runs: [
      [run(7, { status: "queued", conclusion: null })],
      [run(7, { status: "in_progress", conclusion: null })],
      [run(7)],
    ],
    artifacts: { 7: profiles() },
  });
  const result = await plan(api, { clock });
  assert.equal(result.mode, "reuse");
  assert.deepEqual(clock.sleeps, [60_000, 60_000]);
});

test("the plan waits for a running run when an older run of the tree failed", async () => {
  const clock = fakeClock();
  const api = fakeApi({
    runs: [
      [run(9, { status: "in_progress", conclusion: null }), run(4, { conclusion: "failure" })],
      [run(9), run(4, { conclusion: "failure" })],
    ],
    artifacts: { 9: profiles() },
  });
  assert.equal((await plan(api, { clock })).runId, "9");
  assert.equal(clock.sleeps.length, 1);
});

test("a successful run is reused at once while a newer run of the tree still runs", async () => {
  const clock = fakeClock();
  const api = fakeApi({
    runs: [[run(9, { status: "in_progress", conclusion: null }), run(4)]],
    artifacts: { 4: profiles() },
  });
  assert.equal((await plan(api, { clock })).runId, "4");
  assert.deepEqual(clock.sleeps, []);
});

test("the wait stops at the limit and gives train", async () => {
  const clock = fakeClock();
  const api = fakeApi({ runs: [[run(7, { status: "in_progress", conclusion: null })]] });
  const result = await plan(api, { clock, waitMs: 150_000 });
  assert.equal(result.mode, "train");
  assert.equal(result.reason, "Run 7 did not finish within the wait limit.");
  assert.deepEqual(clock.sleeps, [60_000, 60_000, 30_000]);
});

test("a run of another tree does not hold the release", async () => {
  const clock = fakeClock();
  const api = fakeApi({
    runs: [
      [run(7, { status: "in_progress", conclusion: null, head_commit: { tree_id: OTHER_TREE } })],
    ],
  });
  assert.equal((await plan(api, { clock })).mode, "train");
  assert.deepEqual(clock.sleeps, []);
});

test("an API error gives train", async () => {
  for (const broken of ["/git/commits/", "/runs?branch=", "/artifacts"]) {
    const api = fakeApi({
      runs: [[run(7)]],
      artifacts: { 7: profiles() },
      fail: (path) => path.includes(broken),
    });
    const result = await plan(api);
    assert.equal(result.mode, "train", broken);
    assert.match(result.reason, /^The GitHub API failed: GET .* returned HTTP 502$/u);
  }
});

test("the command line rejects values that the plan cannot use", () => {
  const valid = [
    "--tag",
    TAG,
    "--sha",
    RELEASE_SHA,
    "--pgo",
    "true",
    "--targets",
    TARGETS.join(","),
    "--repo",
    REPO,
  ];
  assert.deepEqual(parseOptions(valid, {}), {
    tag: TAG,
    sha: RELEASE_SHA,
    pgo: true,
    repo: REPO,
    waitMinutes: 75,
    pollSeconds: 60,
    targets: TARGETS,
  });
  const replace = (flag, value) => {
    const args = [...valid];
    args[args.indexOf(flag) + 1] = value;
    return args;
  };
  for (const [flag, value] of [
    ["--tag", "3.58.0"],
    ["--tag", "v3.58.0-rc.1"],
    ["--sha", "abc"],
    ["--pgo", "yes"],
    ["--targets", ""],
    ["--targets", "x86_64-unknown-linux-gnu,../evil"],
    ["--repo", "fallow"],
  ]) {
    assert.throws(() => parseOptions(replace(flag, value), {}), undefined, `${flag} ${value}`);
  }
  assert.throws(() => parseOptions([...valid, "--wait-minutes", "-1"], {}));
  assert.equal(parseOptions(valid.slice(0, -2), { GITHUB_REPOSITORY: REPO }).repo, REPO);
});

test("the executable writes the off plan to the step outputs", (t) => {
  const dir = mkdtempSync(join(tmpdir(), "fallow-pgo-plan-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const output = join(dir, "output");
  const summary = join(dir, "summary");
  const result = spawnSync(
    process.execPath,
    [
      "scripts/pgo-release-plan.mjs",
      "--tag",
      TAG,
      "--sha",
      RELEASE_SHA,
      "--pgo",
      "false",
      "--targets",
      TARGETS.join(","),
      "--repo",
      REPO,
    ],
    {
      encoding: "utf8",
      env: {
        PATH: process.env.PATH,
        GITHUB_OUTPUT: output,
        GITHUB_STEP_SUMMARY: summary,
        GITHUB_API_URL: "http://127.0.0.1:9",
        GITHUB_TOKEN: "unused",
      },
    },
  );
  assert.equal(result.status, 0, result.stderr);
  assert.equal(readFileSync(output, "utf8"), "mode=off\nrun-id=\n");
  assert.match(readFileSync(summary, "utf8"), /Mode: `off`/u);
});

test("the executable fails on an invalid tag", () => {
  const result = spawnSync(
    process.execPath,
    ["scripts/pgo-release-plan.mjs", "--tag", "main", "--sha", RELEASE_SHA, "--pgo", "true"],
    { encoding: "utf8", env: { PATH: process.env.PATH, GITHUB_REPOSITORY: REPO } },
  );
  assert.equal(result.status, 1);
  assert.match(result.stderr, /--tag must match vMAJOR\.MINOR\.PATCH/u);
});
