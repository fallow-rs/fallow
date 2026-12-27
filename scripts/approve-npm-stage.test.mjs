import assert from "node:assert/strict";
import { existsSync, mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";

import {
  approveNpmStage,
  checkReleaseRun,
  checkStages,
  parseArguments,
  parseStages,
  tarballUrl,
} from "./approve-npm-stage.mjs";

const VERSION = "3.58.0";
const STAGE_ID = "0b6f1c2e-1111-4222-8333-944455556666";
const COMMIT = "c".repeat(40);
const RUN_ID = "42";
const PINNED = { "@fallow-cli/linux-x64-gnu": VERSION, "@fallow-cli/darwin-arm64": VERSION };

const stage = (fields = {}) => ({
  id: STAGE_ID,
  packageName: "fallow",
  version: VERSION,
  tag: "latest",
  actor: "GitHub Actions",
  actorType: "trusted publisher",
  status: "staged",
  ...fields,
});

const stageList = (...stages) => JSON.stringify(stages);

const RUN_VIEW = {
  workflowName: "Release",
  event: "workflow_dispatch",
  headBranch: "main",
  headSha: COMMIT,
  displayTitle: `Release v${VERSION} from ${COMMIT}`,
};

/**
 * A fake `run` for npm, gh and tar. `stages` is a queue of `npm stage list`
 * outputs; the last one repeats. Only the release run and its `npm-tarballs`
 * artifact download a tarball; any other download target throws.
 */
const fakeRun = ({
  stages,
  built = "tarball",
  staged = "tarball",
  view = {},
  loggedIn = true,
  whoamiError = "npm whoami exited with 1\nnpm error code ENEEDAUTH\nnpm error This command requires you to be logged in.",
  runView = {},
  version = VERSION,
  distTags = () => fail("a stable approval reads no dist-tag"),
}) => {
  const calls = [];
  const queue = [...stages];
  const replies = new Map([
    ["npm whoami", () => (loggedIn ? "maintainer\n" : fail(whoamiError))],
    ["npm stage list fallow --json", () => (queue.length > 1 ? queue.shift() : queue[0])],
    [
      `gh run view ${RUN_ID} --json workflowName,event,headBranch,headSha,displayTitle`,
      () => JSON.stringify({ ...RUN_VIEW, ...runView }),
    ],
    [`npm stage approve ${STAGE_ID}`, () => ""],
    ["npm dist-tag ls fallow", distTags],
    [`npm view fallow@${version} version`, () => `${view.version ?? version}\n`],
    [
      `npm view fallow@${version} dist.attestations.provenance.predicateType`,
      () => `${view.predicate ?? "https://slsa.dev/provenance/v1"}\n`,
    ],
  ]);
  const run = (command, args, options = {}) => {
    calls.push({ command, args, options });
    const key = `${command} ${args.join(" ")}`;
    if (replies.has(key)) return replies.get(key)();
    if (key.startsWith(`gh run download ${RUN_ID} --name npm-tarballs --dir `)) {
      const dir = args.at(-1);
      mkdirSync(join(dir, "20-cli-root"), { recursive: true });
      writeFileSync(join(dir, "20-cli-root", `fallow-${version}.tgz`), built);
      return "";
    }
    if (key === `npm stage download ${STAGE_ID}`) {
      writeFileSync(join(options.cwd, `fallow-${version}-${STAGE_ID}.tgz`), staged);
      return "";
    }
    if (command === "tar" && args[0] === "-xzOf" && args[2] === "package/package.json") {
      return JSON.stringify({ name: "fallow", version: VERSION, optionalDependencies: PINNED });
    }
    throw new Error(`unexpected command: ${key}`);
  };
  return { run, calls };
};

const fail = (message) => {
  throw new Error(message);
};

const deps = (run, { missing = null, missingChecks = Infinity, workDirs = [] } = {}) => {
  let clock = 0;
  let checks = 0;
  return {
    run,
    status: async (url) => {
      if (!missing || !url.includes(missing)) return 200;
      checks += 1;
      return checks <= missingChecks ? 404 : 200;
    },
    log: () => {},
    now: () => clock,
    wait: async (ms) => {
      clock += ms;
    },
    tempDir: () => {
      const dir = mkdtempSync(join(tmpdir(), "approve-stage-test-"));
      workDirs.push(dir);
      return dir;
    },
  };
};

const options = {
  version: VERSION,
  run: RUN_ID,
  commit: COMMIT,
  repo: null,
  waitMinutes: 1,
  pollSeconds: 30,
};

const approved = (calls) => calls.some((call) => call.args.join(" ").startsWith("stage approve"));

test("parseStages reads the JSON stage list", () => {
  assert.deepEqual(parseStages(stageList(stage())), [stage()]);
  assert.deepEqual(parseStages("[]"), []);
  assert.throws(() => parseStages("{}"), /list/u);
});

test("checkStages waits, fails on a foreign or second stage, and accepts one match", () => {
  assert.equal(checkStages([], VERSION).state, "wait");
  for (const fields of [
    { version: "3.57.0" },
    { packageName: "other" },
    { tag: "next" },
    { actor: "a-person" },
    { actor: undefined },
  ]) {
    assert.equal(checkStages([stage(fields)], VERSION).state, "fail", JSON.stringify(fields));
  }
  assert.equal(checkStages([stage(), stage({ id: "x" })], VERSION).state, "fail");
  assert.equal(checkStages([stage({ status: "validating" })], VERSION).state, "wait");
  assert.equal(checkStages([stage({ status: "rejected" })], VERSION).state, "fail");
  assert.deepEqual(checkStages([stage()], VERSION), { state: "ready", id: STAGE_ID });
});

test("checkReleaseRun requires the release dispatch of the version and commit", () => {
  assert.equal(checkReleaseRun(RUN_VIEW, VERSION, COMMIT), null);
  for (const [field, value] of [
    ["workflowName", "CI"],
    ["event", "push"],
    ["headBranch", "feature"],
    ["headSha", "d".repeat(40)],
    ["displayTitle", "Check registry identities from x"],
  ]) {
    assert.match(
      checkReleaseRun({ ...RUN_VIEW, [field]: value }, VERSION, COMMIT),
      new RegExp(field, "u"),
    );
  }
});

test("parseArguments requires the version, the run and the commit", () => {
  const rest = ["--run", RUN_ID, "--commit", COMMIT];
  assert.throws(() => parseArguments([]), /--version/u);
  assert.throws(() => parseArguments(["--version", "3.58", ...rest]), /--version/u);
  assert.throws(() => parseArguments(["--version", VERSION, "--commit", COMMIT]), /--run/u);
  assert.throws(
    () => parseArguments(["--version", VERSION, "--run", "abc", "--commit", COMMIT]),
    /--run/u,
  );
  assert.throws(() => parseArguments(["--version", VERSION, "--run", RUN_ID]), /--commit/u);
  assert.throws(
    () => parseArguments(["--version", VERSION, "--run", RUN_ID, "--commit", "abc"]),
    /--commit/u,
  );
  assert.equal(parseArguments(["--version", `v${VERSION}`, ...rest]).version, VERSION);
});

test("approves after the stage appears and the digests match, then removes the downloads", async () => {
  const workDirs = [];
  const { run, calls } = fakeRun({ stages: ["[]", stageList(stage())] });
  const result = await approveNpmStage(options, deps(run, { workDirs }));
  assert.equal(result.stageId, STAGE_ID);
  const approve = calls.find((call) => call.args.join(" ") === `stage approve ${STAGE_ID}`);
  assert.ok(approve, "the script must approve the stage");
  assert.equal(approve.options.inherit, true, "npm 2FA needs the terminal");
  assert.ok(workDirs.length > 0 && workDirs.every((dir) => !existsSync(dir)));
});

test("never reads artifacts of a run of another commit", async () => {
  const { run, calls } = fakeRun({
    stages: [stageList(stage())],
    runView: { headSha: "d".repeat(40) },
  });
  await assert.rejects(approveNpmStage(options, deps(run)), /headSha/u);
  assert.ok(!calls.some((call) => call.args[1] === "download") && !approved(calls));
});

test("never approves on a digest mismatch, and removes the downloads", async () => {
  const workDirs = [];
  const { run, calls } = fakeRun({ stages: [stageList(stage())], staged: "other bytes" });
  await assert.rejects(
    approveNpmStage(options, deps(run, { workDirs })),
    new RegExp(`differs.*npm stage reject ${STAGE_ID}`, "u"),
  );
  assert.ok(!approved(calls));
  assert.ok(workDirs.every((dir) => !existsSync(dir)));
});

test("never approves a stage at another version or tag, or a second stage", async () => {
  for (const stages of [
    stageList(stage({ version: "3.57.0" })),
    stageList(stage({ tag: "next" })),
    stageList(stage(), stage({ id: "x" })),
  ]) {
    const { run, calls } = fakeRun({ stages: [stages] });
    await assert.rejects(approveNpmStage(options, deps(run)), /Do not approve/u);
    assert.ok(!approved(calls));
  }
});

test("never approves a stage that the workflow identity did not make", async () => {
  const { run, calls } = fakeRun({ stages: [stageList(stage({ actor: "a-person" }))] });
  await assert.rejects(approveNpmStage(options, deps(run)), /staged by 'a-person'/u);
  assert.ok(!approved(calls));
});

test("never approves while a pinned platform package is not public", async () => {
  const { run, calls } = fakeRun({ stages: [stageList(stage())] });
  await assert.rejects(
    approveNpmStage(options, deps(run, { missing: "darwin-arm64" })),
    /@fallow-cli\/darwin-arm64@3\.58\.0 not public after 15 min/u,
  );
  assert.ok(!approved(calls));
});

test("stops after the wait limit when no stage appears", async () => {
  const { run } = fakeRun({ stages: ["[]"] });
  await assert.rejects(
    approveNpmStage(options, deps(run)),
    /no approvable stage of fallow@3\.58\.0 after 1 min/u,
  );
});

test("stops before any check when npm has no login", async () => {
  const { run, calls } = fakeRun({ stages: [stageList(stage())], loggedIn: false });
  await assert.rejects(approveNpmStage(options, deps(run)), /npm login/u);
  assert.equal(calls.length, 1);
});

test("fails when npm does not show the version after the approval", async () => {
  const { run } = fakeRun({ stages: [stageList(stage())], view: { version: "" } });
  await assert.rejects(approveNpmStage(options, deps(run)), /after the approval/u);
});

test("fails when the public version has no SLSA provenance", async () => {
  const { run } = fakeRun({ stages: [stageList(stage())], view: { predicate: "" } });
  await assert.rejects(approveNpmStage(options, deps(run)), /provenance/u);
});

test("tarballUrl names the scoped tarball by its bare name", () => {
  assert.equal(
    tarballUrl("@fallow-cli/linux-x64-gnu", "1.2.3"),
    "https://registry.npmjs.org/@fallow-cli/linux-x64-gnu/-/linux-x64-gnu-1.2.3.tgz",
  );
});

test("waits while npm validates the stage, then approves", async () => {
  const { run, calls } = fakeRun({
    stages: [stageList(stage({ status: "validating" })), stageList(stage())],
  });
  await approveNpmStage(options, deps(run));
  assert.ok(approved(calls));
});

test("waits while a pinned platform package answers 404, then approves", async () => {
  const { run, calls } = fakeRun({ stages: [stageList(stage())] });
  await approveNpmStage(options, deps(run, { missing: "darwin-arm64", missingChecks: 3 }));
  assert.ok(approved(calls));
});

test("runs every npm command outside the repository", async () => {
  const { run, calls } = fakeRun({ stages: [stageList(stage())] });
  await approveNpmStage(options, deps(run));
  const repository = process.cwd();
  for (const call of calls.filter((entry) => entry.command === "npm")) {
    assert.ok(call.options.cwd, `npm ${call.args.join(" ")} has no cwd`);
    assert.ok(
      !call.options.cwd.startsWith(repository),
      `npm ${call.args.join(" ")} runs in the repository`,
    );
  }
});

test("approves a release candidate only on next, with latest at a stable release", async () => {
  const version = "4.0.0-rc.1";
  const candidate = (fields = {}) => stageList(stage({ version, tag: "next", ...fields }));
  const approveCandidate = async ({ stages = [candidate()], tags }) => {
    const queue = [...tags];
    const { run, calls } = fakeRun({
      stages,
      version,
      runView: { displayTitle: `Release v${version} from ${COMMIT}` },
      distTags: () => (queue.length > 1 ? queue.shift() : queue[0]),
    });
    const outcome = approveNpmStage({ ...options, version }, deps(run));
    return { outcome, calls };
  };
  const before = "latest: 3.59.1\n";
  const after = `latest: 3.59.1\nnext: ${version}\n`;

  const good = await approveCandidate({ tags: [before, after] });
  assert.equal((await good.outcome).stageId, STAGE_ID);

  for (const { stages, tags, error, wasApproved } of [
    {
      stages: [candidate({ tag: "latest" })],
      tags: [before],
      error: /tag 'latest'; expected 'next'/u,
    },
    { tags: [`latest: ${version}\n`], error: /not a stable release. Do not approve/u },
    {
      tags: [before, `latest: ${version}\nnext: ${version}\n`],
      error: /moved latest/u,
      wasApproved: true,
    },
    { tags: [before, before], error: /dist-tag next/u, wasApproved: true },
  ]) {
    const { outcome, calls } = await approveCandidate({ stages, tags });
    await assert.rejects(outcome, error);
    assert.equal(approved(calls), wasApproved ?? false, String(error));
  }
});

test("verify-only checks run, stage, digest and pinned packages without calling npm stage approve", async () => {
  const workDirs = [];
  const logs = [];
  const { run, calls } = fakeRun({ stages: ["[]", stageList(stage())] });
  const parsed = parseArguments([
    "--version",
    VERSION,
    "--run",
    RUN_ID,
    "--commit",
    COMMIT,
    "--verify-only",
  ]);
  assert.equal(parsed.verifyOnly, true);
  const result = await approveNpmStage(
    { ...options, verifyOnly: true },
    { ...deps(run, { workDirs }), log: (line) => logs.push(line) },
  );
  assert.equal(result.stageId, STAGE_ID);
  assert.equal(result.stagedVerified, true);
  assert.equal(result.approved, false);
  assert.ok(!approved(calls), "verify-only must not call npm stage approve");
  assert.ok(
    logs.some((line) => line.includes("https://www.npmjs.com/package/fallow?activeTab=versions")),
    `expected npmjs.com link in logs: ${logs.join("\n")}`,
  );
  assert.ok(workDirs.length > 0 && workDirs.every((dir) => !existsSync(dir)));
});

test("verify-only without npm login verifies run, built tarball digest, and pinned packages and warns about unverified stage", async () => {
  for (const whoamiError of [
    "npm whoami exited with 1\nnpm error code ENEEDAUTH",
    "npm whoami exited with 1\nnpm error code E401\nnpm error Unable to authenticate",
  ]) {
    const workDirs = [];
    const logs = [];
    const { run, calls } = fakeRun({ stages: [], loggedIn: false, whoamiError });
    const result = await approveNpmStage(
      { ...options, verifyOnly: true },
      { ...deps(run, { workDirs }), log: (line) => logs.push(line) },
    );
    assert.equal(result.stageId, null);
    assert.equal(result.stagedVerified, false);
    assert.equal(result.approved, false);
    assert.match(result.digest, /^[0-9a-f]{64}$/u);
    assert.ok(!approved(calls), "verify-only must not call npm stage approve");
    assert.ok(
      !calls.some((call) => call.command === "npm" && call.args[0] === "stage"),
      "unauthenticated verify-only must skip npm stage CLI commands",
    );
    const finalLine = logs.at(-1) ?? "";
    assert.match(finalLine, /NOT verified: the staged tarball, its tag, and its actor/u);
    assert.match(finalLine, new RegExp(`sha256 ${result.digest}`, "u"));
    assert.ok(
      finalLine.includes("https://www.npmjs.com/package/fallow?activeTab=versions"),
      `expected npmjs.com link in final log: ${finalLine}`,
    );
    assert.ok(workDirs.length > 0 && workDirs.every((dir) => !existsSync(dir)));
  }
});

test("verify-only rethrows non-auth npm whoami errors instead of downgrading", async () => {
  const { run, calls } = fakeRun({
    stages: [],
    loggedIn: false,
    whoamiError: "spawnSync npm ENOENT",
  });
  await assert.rejects(approveNpmStage({ ...options, verifyOnly: true }, deps(run)), /ENOENT/u);
  assert.equal(calls.length, 1);
});

test("verify-only without npm login still rejects bad release runs, missing pinned packages, and bad RC latest tags", async () => {
  const badRun = fakeRun({
    stages: [],
    loggedIn: false,
    runView: { headSha: "d".repeat(40) },
  });
  await assert.rejects(
    approveNpmStage({ ...options, verifyOnly: true }, deps(badRun.run)),
    /run headSha is/u,
  );

  const missingPinned = fakeRun({ stages: [], loggedIn: false });
  await assert.rejects(
    approveNpmStage(
      { ...options, verifyOnly: true, waitMinutes: 2 },
      deps(missingPinned.run, { missing: "darwin-arm64" }),
    ),
    /darwin-arm64@3\.58\.0 not public after 2 min/u,
  );

  const rcVersion = "4.0.0-rc.1";
  const badRc = fakeRun({
    stages: [],
    loggedIn: false,
    version: rcVersion,
    runView: { displayTitle: `Release v${rcVersion} from ${COMMIT}` },
    distTags: () => `latest: ${rcVersion}\n`,
  });
  await assert.rejects(
    approveNpmStage({ ...options, version: rcVersion, verifyOnly: true }, deps(badRc.run)),
    /not a stable release\. Do not approve/u,
  );
});
