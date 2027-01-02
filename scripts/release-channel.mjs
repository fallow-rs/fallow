// The one place that decides whether a release tag is a stable release or a
// release candidate (RC). The release workflow, release-published.yml and the
// release scripts read the channel from here. No other file repeats the tag
// format.
//
// | Channel  | Tag           | npm dist-tag | GitHub Release |
// | -------- | ------------- | ------------ | -------------- |
// | `stable` | `vX.Y.Z`      | `latest`     | latest         |
// | `rc`     | `vX.Y.Z-rc.N` | `next`       | prerelease     |
//
// N starts at 1 and has no leading zero. An RC must reach only the users who
// ask for it, so the jobs in `CHANNEL_SKIPS.rc` do not run for an RC.
//
// Usage: node scripts/release-channel.mjs outputs --tag <tag>
//   Prints `channel`, `npm_tag` and `version` as `key=value` lines, and appends
//   them to GITHUB_OUTPUT when it is set.
// Usage: node scripts/release-channel.mjs gate --channel <channel>
//   Reads the `needs` context from RELEASE_NEEDS (JSON) and exits 1 unless each
//   job has the result that the channel requires.
//
// This file has no dependencies and imports only Node modules, so a job can
// check out this file alone.

import { appendFileSync, realpathSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

const RELEASE_TAG = /^v(?<version>(?<core>\d+\.\d+\.\d+)(?:-rc\.(?<candidate>[1-9]\d*))?)$/u;

const NPM_TAGS = Object.freeze({ stable: "latest", rc: "next" });

/**
 * The jobs that `release-ready` needs and that a channel skips on purpose. A
 * job that is not in the list of its channel must succeed.
 */
export const CHANNEL_SKIPS = Object.freeze({
  stable: Object.freeze(["npm-candidate-tags"]),
  rc: Object.freeze([
    "publish-crates",
    "mcp-registry-publish",
    "vscode-publish-marketplace",
    "vscode-publish-open-vsx",
    "vscode-public-verify",
  ]),
});

/** Parses a release tag, or returns null when the tag has another format. */
export const parseReleaseTag = (tag) => {
  const groups = typeof tag === "string" ? tag.match(RELEASE_TAG)?.groups : undefined;
  if (!groups) return null;
  const channel = groups.candidate === undefined ? "stable" : "rc";
  return {
    tag,
    version: groups.version,
    coreVersion: groups.core,
    candidate: groups.candidate === undefined ? null : Number(groups.candidate),
    channel,
    npmTag: NPM_TAGS[channel],
    prerelease: channel === "rc",
  };
};

/** Parses a release tag and throws when the tag has another format. */
export const releaseChannel = (tag) => {
  const release = parseReleaseTag(tag);
  if (!release) {
    throw new Error(
      `Release tag must match vMAJOR.MINOR.PATCH or vMAJOR.MINOR.PATCH-rc.N, found '${tag ?? ""}'`,
    );
  }
  return release;
};

/** Parses a release version without the `v`, or returns null. */
export const parseReleaseVersion = (version) => parseReleaseTag(`v${version}`);

/**
 * Compares two parsed releases in semver order. A release candidate comes
 * before the stable release of the same version.
 */
export const compareReleases = (left, right) => {
  const order = ({ coreVersion, candidate }) => [
    ...coreVersion.split(".").map(Number),
    candidate ?? Number.POSITIVE_INFINITY,
  ];
  const rightOrder = order(right);
  const position = order(left).findIndex((value, index) => value !== rightOrder[index]);
  return position === -1 ? 0 : Math.sign(order(left)[position] - rightOrder[position]);
};

/**
 * Compares the results of the needed jobs with the results that the channel
 * requires. Returns one text for each job that differs. A job that the channel
 * skips must be `skipped`: a success means that the release published to a
 * place where it must not publish.
 */
export const gateProblems = (channel, needs) => {
  const skips = Object.hasOwn(CHANNEL_SKIPS, channel) ? CHANNEL_SKIPS[channel] : null;
  if (!skips) return [`unknown release channel '${channel ?? ""}'`];
  const problems = Object.values(CHANNEL_SKIPS)
    .flat()
    .filter((job) => !Object.hasOwn(needs, job))
    .map((job) => `${job}: not in the needs of this job`);
  for (const [job, { result }] of Object.entries(needs)) {
    const expected = skips.includes(job) ? "skipped" : "success";
    if (result !== expected) {
      problems.push(`${job}: result '${result}', expected '${expected}' for a ${channel} release`);
    }
  }
  return problems;
};

const printOutputs = (tag) => {
  const { channel, npmTag, version } = releaseChannel(tag);
  const text = `channel=${channel}\nnpm_tag=${npmTag}\nversion=${version}\n`;
  process.stdout.write(text);
  if (process.env.GITHUB_OUTPUT) appendFileSync(process.env.GITHUB_OUTPUT, text);
};

const runGate = (channel) => {
  const problems = gateProblems(channel, JSON.parse(process.env.RELEASE_NEEDS ?? "{}"));
  for (const problem of problems) console.log(`::error::${problem}`);
  if (problems.length > 0) process.exitCode = 1;
  else console.log(`Each job has the result that a ${channel} release requires.`);
};

const main = () => {
  const { positionals, values } = parseArgs({
    allowPositionals: true,
    options: { tag: { type: "string" }, channel: { type: "string" } },
    strict: true,
  });
  const [command] = positionals;
  if (command === "outputs" && positionals.length === 1) printOutputs(values.tag);
  else if (command === "gate" && positionals.length === 1) runGate(values.channel);
  else throw new Error("usage: release-channel.mjs outputs --tag <tag> | gate --channel <channel>");
};

const isDirectRun = () => {
  try {
    return (
      process.argv[1] !== undefined &&
      realpathSync(process.argv[1]) === realpathSync(fileURLToPath(import.meta.url))
    );
  } catch {
    return false;
  }
};

if (isDirectRun()) {
  try {
    main();
  } catch (error) {
    console.error(`::error::${error.message}`);
    process.exitCode = 1;
  }
}
