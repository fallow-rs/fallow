import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";

import {
  approveNpmStage,
  checkStages,
  parseArguments,
  parseStageList,
  selectReleaseRun,
  tarballUrl,
} from "./approve-npm-stage.mjs";

const VERSION = "3.58.0";
const STAGE_ID = "stg_abc123";

const stageList = (...stages) =>
  stages
    .map(
      ([id, version, stager = "GitHub Actions"]) =>
        `id: ${id}\nversion: ${version}\nstaged by: ${stager}\ncreated: 2026-12-11`,
    )
    .join("\n\n");

const PINNED = { "@fallow-cli/linux-x64-gnu": VERSION, "@fallow-cli/darwin-arm64": VERSION };

/**
 * A fake `run` for npm and gh. `stages` is a queue of `npm stage list`
 * outputs; the last one repeats. The downloads write tarballs with the given
 * bytes into the directory the script passes.
 */
const fakeRun = ({ stages, built = "tarball", staged = "tarball", view = {}, loggedIn = true }) => {
  const calls = [];
  const queue = [...stages];
  const run = (command, args, options = {}) => {
    calls.push({ command, args, options });
    const key = `${command} ${args.join(" ")}`;
    if (key === "npm whoami") {
      if (!loggedIn) throw new Error("npm whoami exited with 1");
      return "maintainer\n";
    }
    if (command === "tar" && args[0] === "-xzOf" && args[2] === "package/package.json") {
      return JSON.stringify({ name: "fallow", version: VERSION, optionalDependencies: PINNED });
    }
    if (key === "npm stage list fallow") {
      return queue.length > 1 ? queue.shift() : queue[0];
    }
    if (command === "gh" && args[0] === "run" && args[1] === "list") {
      return JSON.stringify([
        {
          databaseId: 7,
          displayTitle: `Release v${VERSION} from aaa`,
          createdAt: "2026-12-11T10:00:00Z",
        },
        {
          databaseId: 9,
          displayTitle: `Release v${VERSION} from bbb`,
          createdAt: "2026-12-11T12:00:00Z",
        },
        {
          databaseId: 11,
          displayTitle: "Check registry identities from ccc",
          createdAt: "2026-12-11T13:00:00Z",
        },
      ]);
    }
    if (command === "gh" && args[1] === "download") {
      const dir = args[args.indexOf("--dir") + 1];
      mkdirSync(join(dir, "20-cli-root"), { recursive: true });
      writeFileSync(join(dir, "20-cli-root", `fallow-${VERSION}.tgz`), built);
      return "";
    }
    if (key === `npm stage download ${STAGE_ID}`) {
      writeFileSync(join(options.cwd, `fallow-${VERSION}-${STAGE_ID}.tgz`), staged);
      return "";
    }
    if (key === `npm stage approve ${STAGE_ID}`) return "";
    if (key === `npm view fallow@${VERSION} version`) return `${view.version ?? VERSION}\n`;
    if (key === `npm view fallow@${VERSION} dist.attestations.provenance.predicateType`) {
      return `${view.predicate ?? "https://slsa.dev/provenance/v1"}\n`;
    }
    throw new Error(`unexpected command: ${key}`);
  };
  return { run, calls };
};

const deps = (run, { missing = null } = {}) => {
  let clock = 0;
  return {
    run,
    status: async (url) => (missing && url.includes(missing) ? 404 : 200),
    log: () => {},
    now: () => clock,
    wait: async (ms) => {
      clock += ms;
    },
    tempDir: () => mkdtempSync(join(tmpdir(), "approve-stage-test-")),
  };
};

const options = { version: VERSION, run: "42", repo: null, waitMinutes: 1, pollSeconds: 30 };

test("parseStageList reads id, version and stager", () => {
  assert.deepEqual(parseStageList(stageList(["a", "1.0.0"], ["b", "2.0.0", "someone"])), [
    { id: "a", version: "1.0.0", stagedBy: "GitHub Actions" },
    { id: "b", version: "2.0.0", stagedBy: "someone" },
  ]);
  assert.deepEqual(parseStageList('No staged versions of package name "fallow".'), []);
});

test("checkStages waits, fails on a foreign or second stage, and accepts one match", () => {
  assert.equal(checkStages([], VERSION).state, "wait");
  assert.equal(checkStages([{ id: "a", version: "3.57.0" }], VERSION).state, "fail");
  assert.equal(
    checkStages(
      [
        { id: "a", version: VERSION },
        { id: "b", version: VERSION },
      ],
      VERSION,
    ).state,
    "fail",
  );
  assert.equal(
    checkStages([{ id: "a", version: VERSION, stagedBy: "someone" }], VERSION).state,
    "fail",
  );
  assert.deepEqual(
    checkStages([{ id: "a", version: VERSION, stagedBy: "GitHub Actions" }], VERSION),
    {
      state: "ready",
      id: "a",
    },
  );
});

test("selectReleaseRun picks the newest release run of the version", () => {
  const runs = [
    {
      databaseId: 1,
      displayTitle: `Release v${VERSION} from a`,
      createdAt: "2026-12-11T10:00:00Z",
    },
    {
      databaseId: 2,
      displayTitle: `Release v${VERSION} from b`,
      createdAt: "2026-12-11T11:00:00Z",
    },
    { databaseId: 3, displayTitle: "Release v3.58.10 from c", createdAt: "2026-12-11T12:00:00Z" },
  ];
  assert.equal(selectReleaseRun(runs, VERSION), 2);
  assert.equal(selectReleaseRun(runs, "9.9.9"), null);
});

test("parseArguments requires a version and accepts a v prefix", () => {
  assert.throws(() => parseArguments([]), /--version/u);
  assert.throws(() => parseArguments(["--version", "3.58"]), /--version/u);
  assert.throws(() => parseArguments(["--version", VERSION, "--run", "abc"]), /--run/u);
  assert.equal(parseArguments(["--version", `v${VERSION}`]).version, VERSION);
});

test("approves after the stage appears and the digests match", async () => {
  const { run, calls } = fakeRun({
    stages: ["No staged versions.", stageList([STAGE_ID, VERSION])],
  });
  const result = await approveNpmStage(options, deps(run));
  assert.equal(result.stageId, STAGE_ID);
  const approve = calls.find((call) => call.args.join(" ") === `stage approve ${STAGE_ID}`);
  assert.ok(approve, "the script must approve the stage");
  assert.equal(approve.options.inherit, true, "npm 2FA needs the terminal");
});

test("finds the release run from the version when --run is absent", async () => {
  const { run, calls } = fakeRun({ stages: [stageList([STAGE_ID, VERSION])] });
  const result = await approveNpmStage({ ...options, run: null }, deps(run));
  assert.equal(result.releaseRun, 9);
  assert.ok(calls.some((call) => call.args.slice(0, 3).join(" ") === "run download 9"));
});

test("never approves on a digest mismatch", async () => {
  const { run, calls } = fakeRun({
    stages: [stageList([STAGE_ID, VERSION])],
    staged: "other bytes",
  });
  await assert.rejects(
    approveNpmStage(options, deps(run)),
    /differs.*npm stage reject stg_abc123/u,
  );
  assert.ok(!calls.some((call) => call.args[1] === "approve"));
});

test("never approves a stage at another version or a second stage", async () => {
  for (const stages of [
    stageList([STAGE_ID, "3.57.0"]),
    stageList([STAGE_ID, VERSION], ["x", VERSION]),
  ]) {
    const { run, calls } = fakeRun({ stages: [stages] });
    await assert.rejects(approveNpmStage(options, deps(run)), /Do not approve/u);
    assert.ok(!calls.some((call) => call.args[1] === "approve"));
  }
});

test("stops after the wait limit when no stage appears", async () => {
  const { run } = fakeRun({ stages: ["No staged versions."] });
  await assert.rejects(
    approveNpmStage(options, deps(run)),
    /no stage of fallow@3\.58\.0 after 1 min/u,
  );
});

test("fails when the public version has no SLSA provenance", async () => {
  const { run } = fakeRun({ stages: [stageList([STAGE_ID, VERSION])], view: { predicate: "" } });
  await assert.rejects(approveNpmStage(options, deps(run)), /provenance/u);
});

test("never approves a stage that the workflow identity did not make", async () => {
  const { run, calls } = fakeRun({ stages: [stageList([STAGE_ID, VERSION, "a-person"])] });
  await assert.rejects(approveNpmStage(options, deps(run)), /staged by 'a-person'/u);
  assert.ok(!calls.some((call) => call.args[1] === "approve"));
});

test("never approves while a pinned platform package is not public", async () => {
  const { run, calls } = fakeRun({ stages: [stageList([STAGE_ID, VERSION])] });
  await assert.rejects(
    approveNpmStage(options, deps(run, { missing: "darwin-arm64" })),
    /@fallow-cli\/darwin-arm64@3\.58\.0 is not public \(HTTP 404\)/u,
  );
  assert.ok(!calls.some((call) => call.args[1] === "approve"));
});

test("stops before any check when npm has no login", async () => {
  const { run, calls } = fakeRun({ stages: [stageList([STAGE_ID, VERSION])], loggedIn: false });
  await assert.rejects(approveNpmStage(options, deps(run)), /npm login/u);
  assert.equal(calls.length, 1);
});

test("tarballUrl names the scoped tarball by its bare name", () => {
  assert.equal(
    tarballUrl("@fallow-cli/linux-x64-gnu", "1.2.3"),
    "https://registry.npmjs.org/@fallow-cli/linux-x64-gnu/-/linux-x64-gnu-1.2.3.tgz",
  );
});
