import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdtempSync, readFileSync, readdirSync, rmSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { crc32, deflateRawSync } from "node:zlib";

import {
  PROFILE_FILE,
  WORKFLOW_FILE,
  parseOptions,
  planPgo,
  releaseBranch,
  zipEntry,
} from "./pgo-release-plan.mjs";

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
  run_attempt: 1,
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

/** Returns a zip archive with one file, as upload-artifact writes it. */
const zipOf = (name, content, { method = 8 } = {}) => {
  const data = method === 8 ? deflateRawSync(content) : Buffer.from(content);
  const fileName = Buffer.from(name);
  const local = Buffer.alloc(30);
  local.writeUInt32LE(0x04034b50, 0);
  local.writeUInt16LE(20, 4);
  local.writeUInt16LE(method, 8);
  local.writeUInt32LE(crc32(content), 14);
  local.writeUInt32LE(data.length, 18);
  local.writeUInt32LE(content.length, 22);
  local.writeUInt16LE(fileName.length, 26);
  const directory = Buffer.alloc(46);
  directory.writeUInt32LE(0x02014b50, 0);
  directory.writeUInt16LE(20, 4);
  directory.writeUInt16LE(20, 6);
  directory.writeUInt16LE(method, 10);
  directory.writeUInt32LE(crc32(content), 16);
  directory.writeUInt32LE(data.length, 20);
  directory.writeUInt32LE(content.length, 24);
  directory.writeUInt16LE(fileName.length, 28);
  directory.writeUInt32LE(0, 42);
  const directoryOffset = local.length + fileName.length + data.length;
  const end = Buffer.alloc(22);
  end.writeUInt32LE(0x06054b50, 0);
  end.writeUInt16LE(1, 8);
  end.writeUInt16LE(1, 10);
  end.writeUInt32LE(directory.length + fileName.length, 12);
  end.writeUInt32LE(directoryOffset, 16);
  return Buffer.concat([local, fileName, data, directory, fileName, end]);
};

const sha256 = (buffer) => `sha256:${createHash("sha256").update(buffer).digest("hex")}`;

/** The profile of an artifact ID, so a test can see which ID it got. */
const profileOf = (id) => Buffer.from(`profile of artifact ${id}`);
const archiveOf = (id) => zipOf(PROFILE_FILE, profileOf(id));

/** The profile artifacts of run `runId`, one per target, IDs `runId * 100 + i`. */
const profiles = (runId, targets = TARGETS, extra = {}) => ({
  artifacts: targets.map((target, index) => {
    const id = runId * 100 + index;
    return {
      id,
      name: `pgo-profile-${target}`,
      expired: false,
      digest: sha256(archiveOf(id)),
      workflow_run: { id: runId },
      ...extra,
    };
  }),
});

/** Returns `profiles(7)` with each artifact changed by `change`. */
const profilesOf7 = (change) => ({ artifacts: profiles(7).artifacts.map(change) });

/** A fake artifact download that serves `archiveOf(id)` and keeps each ID. */
const fakeDownload = ({ fail } = {}) => {
  const ids = [];
  const download = async (id) => {
    ids.push(id);
    if (fail?.(id)) throw new Error(`GET artifact ${id} returned HTTP 410`);
    return archiveOf(id);
  };
  return Object.assign(download, { ids });
};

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

const stageRoot = mkdtempSync(join(tmpdir(), "fallow-pgo-stage-"));
test.after(() => rmSync(stageRoot, { recursive: true, force: true }));
let stageCount = 0;
const newStageDir = () => {
  stageCount += 1;
  return join(stageRoot, `stage-${stageCount}`);
};

const plan = (api, overrides = {}) =>
  planPgo({
    pgo: true,
    tag: TAG,
    sha: RELEASE_SHA,
    repo: REPO,
    targets: TARGETS,
    api,
    download: fakeDownload(),
    stageDir: newStageDir(),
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

test("a successful run of the release tree with every profile is staged and reused", async () => {
  const api = fakeApi({ runs: [[run(7)]], artifacts: { 7: profiles(7) } });
  const download = fakeDownload();
  const stageDir = newStageDir();
  const result = await plan(api, { download, stageDir });
  assert.equal(result.mode, "reuse");
  assert.equal(result.runId, "7");
  assert.equal(result.runUrl, `https://github.com/${REPO}/actions/runs/7`);
  // The plan carries the artifact IDs, and the stage holds exactly those.
  assert.deepEqual(
    result.artifacts.map(({ target, id }) => [target, id]),
    [
      [TARGETS[0], 700],
      [TARGETS[1], 701],
    ],
  );
  assert.deepEqual(download.ids, [700, 701]);
  assert.deepEqual(readdirSync(stageDir).toSorted(), TARGETS.toSorted());
  for (const { target, id } of result.artifacts) {
    assert.deepEqual(readFileSync(join(stageDir, target, PROFILE_FILE)), profileOf(id));
  }
});

test("a rerun run is never reused, because its artifact list mixes attempts", async () => {
  const rerun = await plan(
    fakeApi({ runs: [[run(7, { run_attempt: 2 })]], artifacts: { 7: profiles(7) } }),
  );
  assert.equal(rerun.mode, "train");
  assert.match(rerun.reason, /run 7 is attempt 2/u);

  // A running second attempt does not hold the release.
  const clock = fakeClock();
  const running = await plan(
    fakeApi({ runs: [[run(7, { run_attempt: 2, status: "in_progress", conclusion: null })]] }),
    { clock },
  );
  assert.equal(running.mode, "train");
  assert.deepEqual(clock.sleeps, []);

  // An older first attempt of the same tree is still reused.
  const older = await plan(
    fakeApi({
      runs: [[run(9, { run_attempt: 3 }), run(4)]],
      artifacts: { 9: profiles(9), 4: profiles(4) },
    }),
  );
  assert.equal(older.runId, "4");
});

test("two artifacts with one profile name are refused", async () => {
  const { artifacts } = profiles(7);
  const duplicate = { ...artifacts[1], id: 799 };
  const download = fakeDownload();
  const result = await plan(
    fakeApi({ runs: [[run(7)]], artifacts: { 7: { artifacts: [...artifacts, duplicate] } } }),
    { download },
  );
  assert.equal(result.mode, "train");
  assert.match(result.reason, /2 artifacts named pgo-profile-aarch64-apple-darwin/u);
  assert.deepEqual(download.ids, []);
});

test("an artifact of another run is refused", async () => {
  const download = fakeDownload();
  const foreign = profilesOf7((artifact, index) =>
    index === 0 ? { ...artifact, workflow_run: { id: 6 } } : artifact,
  );
  const result = await plan(fakeApi({ runs: [[run(7)]], artifacts: { 7: foreign } }), {
    download,
  });
  assert.equal(result.mode, "train");
  assert.match(result.reason, /pgo-profile-x86_64-unknown-linux-gnu belongs to run 6/u);
  assert.deepEqual(download.ids, []);

  const unbound = profilesOf7(({ workflow_run: _run, ...artifact }) => artifact);
  const missing = await plan(fakeApi({ runs: [[run(7)]], artifacts: { 7: unbound } }));
  assert.equal(missing.mode, "train");
  assert.match(missing.reason, /belongs to run undefined/u);

  const badId = profilesOf7((artifact) => ({ ...artifact, id: "700" }));
  const text = await plan(fakeApi({ runs: [[run(7)]], artifacts: { 7: badId } }));
  assert.match(text.reason, /has no valid ID/u);
});

test("a staging failure gives train", async (t) => {
  const noDigest = profilesOf7((artifact) => ({ ...artifact, digest: null }));
  const failures = {
    "download fails": { download: fakeDownload({ fail: (id) => id === 701 }) },
    "digest differs": {
      artifacts: profilesOf7((artifact) => ({ ...artifact, digest: sha256(Buffer.from("x")) })),
    },
    "unknown digest": { artifacts: profilesOf7((artifact) => ({ ...artifact, digest: "md5:0" })) },
    "empty profile": {
      download: async () => zipOf(PROFILE_FILE, Buffer.alloc(0)),
      artifacts: noDigest,
    },
    "no profile file": {
      download: async () => zipOf("other.txt", Buffer.from("x")),
      artifacts: noDigest,
    },
    "not a zip": {
      download: async () => Buffer.from("<html></html> and more text"),
      artifacts: noDigest,
    },
  };
  for (const [name, { download, artifacts = profiles(7) }] of Object.entries(failures)) {
    await t.test(name, async () => {
      const options = download ? { download } : {};
      const result = await plan(
        fakeApi({ runs: [[run(7)]], artifacts: { 7: artifacts } }),
        options,
      );
      assert.equal(result.mode, "train");
      assert.match(result.reason, /^Run 7 matches, but its profiles failed to stage: /u);
      assert.equal(result.artifacts, undefined);
    });
  }

  await t.test("stage directory not empty", async () => {
    const stageDir = newStageDir();
    await plan(fakeApi({ runs: [[run(7)]], artifacts: { 7: profiles(7) } }), { stageDir });
    const again = await plan(fakeApi({ runs: [[run(7)]], artifacts: { 7: profiles(7) } }), {
      stageDir,
    });
    assert.equal(again.mode, "train");
    assert.match(again.reason, /is not empty/u);
  });
});

test("the zip reader checks the profile that it returns", () => {
  const content = Buffer.from("profile");
  assert.deepEqual(zipEntry(zipOf(PROFILE_FILE, content), PROFILE_FILE), content);
  assert.deepEqual(zipEntry(zipOf(PROFILE_FILE, content, { method: 0 }), PROFILE_FILE), content);
  const corrupt = zipOf(PROFILE_FILE, content, { method: 0 });
  corrupt[30 + PROFILE_FILE.length] ^= 1;
  assert.throws(() => zipEntry(corrupt, PROFILE_FILE), /fails its size or CRC check/u);
  assert.throws(() => zipEntry(zipOf("a", content), PROFILE_FILE), /has 0 files named/u);
  const stored = zipOf(PROFILE_FILE, content, { method: 0 });
  stored.writeUInt16LE(12, 30 + PROFILE_FILE.length + content.length + 10);
  assert.throws(() => zipEntry(stored, PROFILE_FILE), /uses zip method 12/u);
  assert.throws(() => zipEntry(Buffer.alloc(30), PROFILE_FILE), /not a zip archive/u);
});

test("a manual run on the release branch is reused", async () => {
  const api = fakeApi({
    runs: [[run(7, { event: "workflow_dispatch" })]],
    artifacts: { 7: profiles(7) },
  });
  assert.equal((await plan(api)).runId, "7");
});

test("the newest successful run of the release tree wins", async () => {
  const api = fakeApi({
    runs: [[run(3), run(9), run(5, { head_commit: { tree_id: OTHER_TREE } })]],
    artifacts: { 3: profiles(3), 9: profiles(9) },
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
  const artifacts = Object.fromEntries(foreign.map((r) => [r.id, profiles(r.id)]));
  const result = await plan(fakeApi({ runs: [foreign], artifacts }));
  assert.equal(result.mode, "train");
  assert.match(result.reason, /trained tree 111111111111 of the release commit/u);
});

test("the tree comes from the commit API when the run has no head commit", async () => {
  const sha = "c".repeat(40);
  const api = fakeApi({
    runs: [[run(7, { head_sha: sha, head_commit: null })]],
    artifacts: { 7: profiles(7) },
    commits: { [sha]: RELEASE_TREE },
  });
  assert.equal((await plan(api)).mode, "reuse");
  assert.ok(api.calls.includes(`repos/${REPO}/git/commits/${sha}`));
});

test("a run without a profile for every target is not reused", async () => {
  const missing = await plan(
    fakeApi({ runs: [[run(7)]], artifacts: { 7: profiles(7, TARGETS.slice(0, 1)) } }),
  );
  assert.equal(missing.mode, "train");
  assert.match(missing.reason, /run 7 has no pgo-profile-aarch64-apple-darwin/u);

  const expired = await plan(
    fakeApi({ runs: [[run(7)]], artifacts: { 7: profiles(7, TARGETS, { expired: true }) } }),
  );
  assert.equal(expired.mode, "train");
  assert.match(expired.reason, /pgo-profile-x86_64-unknown-linux-gnu expired/u);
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
    artifacts: { 7: profiles(7) },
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
    artifacts: { 9: profiles(9) },
  });
  assert.equal((await plan(api, { clock })).runId, "9");
  assert.equal(clock.sleeps.length, 1);
});

test("a successful run is reused at once while a newer run of the tree still runs", async () => {
  const clock = fakeClock();
  const api = fakeApi({
    runs: [[run(9, { status: "in_progress", conclusion: null }), run(4)]],
    artifacts: { 4: profiles(4) },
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
      artifacts: { 7: profiles(7) },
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
    "--stage-dir",
    "/tmp/stage",
    "--repo",
    REPO,
  ];
  assert.deepEqual(parseOptions(valid, {}), {
    tag: TAG,
    sha: RELEASE_SHA,
    pgo: true,
    repo: REPO,
    stageDir: "/tmp/stage",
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
    ["--tag", "v3.58.0-rc.0"],
    ["--tag", "v3.58.0-beta.1"],
    ["--sha", "abc"],
    ["--pgo", "yes"],
    ["--targets", ""],
    ["--targets", "x86_64-unknown-linux-gnu,../evil"],
    ["--repo", "fallow"],
    ["--stage-dir", ""],
  ]) {
    assert.throws(() => parseOptions(replace(flag, value), {}), undefined, `${flag} ${value}`);
  }
  assert.equal(parseOptions(replace("--tag", "v3.58.0-rc.1"), {}).tag, "v3.58.0-rc.1");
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
      "--stage-dir",
      join(dir, "stage"),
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
  assert.equal(readFileSync(output, "utf8"), "mode=off\nrun-id=\nartifact-ids=\n");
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

/** Serves the REST paths of one reusable run, with a redirect per artifact. */
const restServer = (requests) =>
  createServer((request, response) => {
    requests.push(`${request.url} ${request.headers.authorization ?? "-"}`);
    const url = request.url.slice(1);
    const json = {
      [RUNS_PATH]: { workflow_runs: [run(7)] },
      [`repos/${REPO}/git/commits/${RELEASE_SHA}`]: { tree: { sha: RELEASE_TREE } },
      [`repos/${REPO}/actions/runs/7/artifacts?per_page=100`]: profiles(7),
    }[url];
    const zip = url.match(/^repos\/[^/]+\/[^/]+\/actions\/artifacts\/(\d+)\/zip$/u)?.[1];
    const blob = url.match(/^blob\/(\d+)$/u)?.[1];
    if (json) {
      response.writeHead(200, { "content-type": "application/json" });
      response.end(JSON.stringify(json));
    } else if (zip) {
      // GitHub answers with a redirect to the storage host.
      response.writeHead(302, { location: `/blob/${zip}` });
      response.end();
    } else if (blob) {
      response.writeHead(200, { "content-type": "application/zip" });
      response.end(archiveOf(Number(blob)));
    } else {
      response.writeHead(404);
      response.end();
    }
  });

test("the executable downloads each planned artifact by ID through the REST API", async (t) => {
  const dir = mkdtempSync(join(tmpdir(), "fallow-pgo-plan-"));
  const requests = [];
  const server = restServer(requests);
  await new Promise((done) => server.listen(0, "127.0.0.1", done));
  t.after(() => {
    server.close();
    rmSync(dir, { recursive: true, force: true });
  });
  const output = join(dir, "output");
  const stage = join(dir, "stage");
  const child = spawn(
    process.execPath,
    [
      "scripts/pgo-release-plan.mjs",
      "--tag",
      TAG,
      "--sha",
      RELEASE_SHA,
      "--pgo",
      "true",
      "--targets",
      TARGETS.join(","),
      "--stage-dir",
      stage,
      "--repo",
      REPO,
    ],
    {
      env: {
        PATH: process.env.PATH,
        GITHUB_OUTPUT: output,
        GITHUB_API_URL: `http://127.0.0.1:${server.address().port}`,
        GITHUB_TOKEN: "test-token",
      },
    },
  );
  let stderr = "";
  child.stderr.on("data", (chunk) => {
    stderr += chunk;
  });
  const status = await new Promise((done) => child.on("close", done));
  assert.equal(status, 0, stderr);
  assert.equal(readFileSync(output, "utf8"), "mode=reuse\nrun-id=7\nartifact-ids=700,701\n");
  assert.deepEqual(readFileSync(join(stage, TARGETS[1], PROFILE_FILE)), profileOf(701));
  assert.ok(requests.includes(`/repos/${REPO}/actions/artifacts/700/zip Bearer test-token`));
  assert.ok(requests.some((line) => line.startsWith("/blob/701 ")));
});
