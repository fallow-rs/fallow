import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";

import {
  CHANNEL_SKIPS,
  compareReleases,
  gateProblems,
  parseReleaseTag,
  parseReleaseVersion,
} from "./release-channel.mjs";

const SCRIPT = "scripts/release-channel.mjs";

const start = (args, env = {}) =>
  spawnSync(process.execPath, [SCRIPT, ...args], {
    encoding: "utf8",
    env: { ...process.env, GITHUB_OUTPUT: "", ...env },
  });

test("a tag is a stable release, a release candidate, or refused", () => {
  assert.deepEqual(parseReleaseTag("v4.0.0"), {
    tag: "v4.0.0",
    version: "4.0.0",
    coreVersion: "4.0.0",
    candidate: null,
    channel: "stable",
    npmTag: "latest",
    prerelease: false,
  });
  assert.deepEqual(parseReleaseTag("v4.0.0-rc.12"), {
    tag: "v4.0.0-rc.12",
    version: "4.0.0-rc.12",
    coreVersion: "4.0.0",
    candidate: 12,
    channel: "rc",
    npmTag: "next",
    prerelease: true,
  });
  for (const tag of [
    "4.0.0",
    "v4.0",
    "v4.0.0-rc",
    "v4.0.0-rc.0",
    "v4.0.0-rc.01",
    "v4.0.0-rc.1.2",
    "v4.0.0-RC.1",
    "v4.0.0-beta.1",
    "v4.0.0+build",
    "v4.0.0-rc.1\n",
    " v4.0.0",
    "",
    undefined,
  ]) {
    assert.equal(parseReleaseTag(tag), null, JSON.stringify(tag));
  }
});

test("release candidates sort below their stable release", () => {
  const ordered = ["3.59.1", "4.0.0-rc.1", "4.0.0-rc.2", "4.0.0-rc.10", "4.0.0", "4.0.1"].map(
    parseReleaseVersion,
  );
  for (const [index, release] of ordered.entries()) {
    assert.equal(compareReleases(release, release), 0);
    for (const later of ordered.slice(index + 1)) {
      assert.equal(compareReleases(release, later), -1, `${release.version} < ${later.version}`);
      assert.equal(compareReleases(later, release), 1);
    }
  }
});

/** The `needs` context of release-ready after a run without a failure. */
const passingNeeds = (channel) =>
  Object.fromEntries(
    [
      "release-context",
      "npm-publish",
      "release-assets",
      ...Object.values(CHANNEL_SKIPS).flat(),
    ].map((job) => [job, { result: CHANNEL_SKIPS[channel].includes(job) ? "skipped" : "success" }]),
  );

test("the gate accepts only the skips of the channel", () => {
  for (const channel of ["stable", "rc"]) {
    const needs = passingNeeds(channel);
    assert.deepEqual(gateProblems(channel, needs), []);
    for (const [job, { result: passing }] of Object.entries(needs)) {
      for (const result of ["success", "skipped", "failure", "cancelled"]) {
        if (result === passing) continue;
        const problems = gateProblems(channel, { ...needs, [job]: { result } });
        assert.equal(problems.length, 1, `${channel}: ${job} ${result}`);
        assert.match(problems[0], new RegExp(`^${job}: `, "u"));
      }
    }
  }
  assert.notDeepEqual(gateProblems("stable", passingNeeds("rc")), []);
  assert.notDeepEqual(gateProblems("rc", passingNeeds("stable")), []);
});

test("the gate fails on an unknown channel and on a missing job", () => {
  for (const channel of ["", undefined, "beta", "toString"]) {
    assert.match(gateProblems(channel, passingNeeds("rc"))[0], /unknown release channel/u);
  }
  const { "publish-crates": _removed, ...needs } = passingNeeds("stable");
  assert.deepEqual(gateProblems("stable", needs), ["publish-crates: not in the needs of this job"]);
});

test("node scripts/release-channel.mjs writes the outputs and enforces the gate", (t) => {
  const dir = mkdtempSync(join(tmpdir(), "fallow-release-channel-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const output = join(dir, "output");

  const outputs = start(["outputs", "--tag", "v4.0.0-rc.1"], { GITHUB_OUTPUT: output });
  assert.equal(outputs.status, 0, outputs.stderr);
  assert.equal(readFileSync(output, "utf8"), "channel=rc\nnpm_tag=next\nversion=4.0.0-rc.1\n");

  const refused = start(["outputs", "--tag", "v4.0.0-beta.1"]);
  assert.equal(refused.status, 1);
  assert.match(refused.stderr, /::error::Release tag must match vMAJOR\.MINOR\.PATCH/u);

  const gate = (channel, needs) =>
    start(["gate", "--channel", channel], { RELEASE_NEEDS: JSON.stringify(needs) });
  assert.equal(gate("rc", passingNeeds("rc")).status, 0);
  const skippedStable = gate("stable", passingNeeds("rc"));
  assert.equal(skippedStable.status, 1);
  assert.match(skippedStable.stdout, /::error::publish-crates: result 'skipped'/u);
  assert.equal(gate("", passingNeeds("rc")).status, 1);
  assert.equal(start(["gate", "--channel", "rc"]).status, 1);
});
