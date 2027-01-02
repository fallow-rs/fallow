// Decides where a release gets its PGO profiles.
//
// pgo-release-profile.yml trains the PGO profiles on the head of the release
// pull request (branch `chore/release-<tag>`) before the release starts. A
// profile matches only a build with the same sources, toolchain and crate
// versions. So the release reuses those profiles only when the run trained a
// commit with the same tree as the release commit. In all other cases the
// release trains its own profiles.
//
// The plan accepts only the first attempt of a run. A rerun keeps the
// artifacts of the earlier attempts, so one name can then point to more than
// one artifact. Each target needs exactly one `pgo-profile-<target>` artifact
// of that run. The plan downloads each artifact by its ID, checks it, and
// writes `<stage-dir>/<target>/fallow.profdata`. Only a complete stage gives
// mode=reuse. The release uploads the stage as one artifact of its own run.
//
// Usage: node scripts/pgo-release-plan.mjs --tag <vX.Y.Z[-rc.N]> --sha <sha>
//        --pgo <true|false> --targets <triple,...> --stage-dir <dir>
//        [--wait-minutes 75] [--poll-seconds 60] [--repo owner/name]
// Token: GITHUB_TOKEN or GH_TOKEN (needs `actions: read` and `contents: read`).
//
// Output (GITHUB_OUTPUT):
//   mode=off     the `pgo` input is false
//   mode=reuse   run-id=<id> of a successful pgo-release-profile.yml run,
//                artifact-ids=<id,...> of the staged profiles in target order
//   mode=train   the release trains its own profiles
// An API error or a staging error gives mode=train, because the release can
// always train.

import { createHash } from "node:crypto";
import { appendFileSync, realpathSync } from "node:fs";
import { mkdir, readdir, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import { crc32, inflateRawSync } from "node:zlib";

import { parseReleaseTag } from "./release-channel.mjs";

export const WORKFLOW_FILE = "pgo-release-profile.yml";
const WORKFLOW_PATH = `.github/workflows/${WORKFLOW_FILE}`;
/** The events that pgo-release-profile.yml accepts. */
const TRAINING_EVENTS = new Set(["pull_request", "workflow_dispatch"]);
const SHA = /^[0-9a-f]{40}$/u;
const TARGET = /^[a-z0-9_]+(?:-[a-z0-9_]+)+$/u;
const REPO = /^[\w.-]+\/[\w.-]+$/u;
const API_ATTEMPTS = 3;
const API_RETRY_MS = 5_000;
const FETCH_TIMEOUT_MS = 30_000;
const DOWNLOAD_TIMEOUT_MS = 300_000;
const SHORT_SHA_LENGTH = 12;
const OFF_PLAN = Object.freeze({ mode: "off", reason: "The `pgo` input is false." });
/** The file in each profile artifact. */
export const PROFILE_FILE = "fallow.profdata";

const profileArtifact = (target) => `pgo-profile-${target}`;

export const releaseBranch = (tag) => `chore/release-${tag}`;

const shortSha = (sha) => String(sha).slice(0, SHORT_SHA_LENGTH);

const newestFirst = (a, b) =>
  String(b.created_at).localeCompare(String(a.created_at)) || Number(b.id) - Number(a.id);

const train = (reason) => ({ mode: "train", reason });

const isRunning = (run) => run.status !== "completed";

const isSuccessful = (run) => run.status === "completed" && run.conclusion === "success";

const isFirstAttempt = (run) => run.run_attempt === 1;

const isArtifactId = (id) => Number.isSafeInteger(id) && id > 0;

/**
 * Returns `{ artifacts }` with one profile artifact per target, or
 * `{ problems }` when the run does not have exactly one usable artifact for
 * each target.
 */
const profileArtifacts = (run, artifacts, targets) => {
  const chosen = [];
  const problems = [];
  for (const target of targets) {
    const name = profileArtifact(target);
    const named = artifacts.filter((artifact) => artifact.name === name);
    const [artifact] = named;
    if (named.length === 0) problems.push(`no ${name}`);
    else if (named.length > 1) problems.push(`${named.length} artifacts named ${name}`);
    else if (artifact.expired) problems.push(`${name} expired`);
    else if (artifact.workflow_run?.id !== run.id) {
      problems.push(`${name} belongs to run ${artifact.workflow_run?.id}`);
    } else if (!isArtifactId(artifact.id)) problems.push(`${name} has no valid ID`);
    else chosen.push({ target, id: artifact.id, digest: artifact.digest ?? null });
  }
  return problems.length > 0 ? { problems } : { artifacts: chosen };
};

/** A run of the training workflow for the release branch of this repository. */
const isTrainingRun = (run, branch, repo) =>
  run.head_branch === branch &&
  TRAINING_EVENTS.has(run.event) &&
  run.head_repository?.full_name === repo &&
  (!run.path || run.path.startsWith(WORKFLOW_PATH));

/** The GitHub reads of the plan. It keeps each commit tree and profile list. */
const planSource = ({ api, repo, branch, targets }) => {
  const trees = new Map();
  const profiles = new Map();
  const treeOf = async (commitSha) => {
    if (!trees.has(commitSha)) {
      const commit = await api.get(`repos/${repo}/git/commits/${commitSha}`);
      trees.set(commitSha, commit.tree?.sha);
    }
    return trees.get(commitSha);
  };
  return {
    treeOf,
    /** Returns the training runs of the release branch, newest first. */
    async trainingRuns() {
      const { workflow_runs: runs = [] } = await api.get(
        `repos/${repo}/actions/workflows/${WORKFLOW_FILE}/runs?branch=${encodeURIComponent(branch)}&per_page=100`,
      );
      return runs.filter((run) => isTrainingRun(run, branch, repo)).toSorted(newestFirst);
    },
    /** Returns the runs that trained a commit with the given tree. */
    async withTree(runs, tree) {
      const matching = [];
      for (const run of runs) {
        const runTree = run.head_commit?.tree_id ?? (await treeOf(run.head_sha));
        if (runTree === tree) matching.push(run);
      }
      return matching;
    },
    /** Returns the profile artifacts of the run, see `profileArtifacts`. */
    async profiles(run) {
      if (!profiles.has(run.id)) {
        const { artifacts = [] } = await api.get(
          `repos/${repo}/actions/runs/${run.id}/artifacts?per_page=100`,
        );
        profiles.set(run.id, profileArtifacts(run, artifacts, targets));
      }
      return profiles.get(run.id);
    },
  };
};

/**
 * Returns the plan for one look at the runs, or null while a run of the
 * release tree runs and no finished run can be reused.
 */
const planFromRuns = async ({ source, candidates, matching, branch, releaseTree }) => {
  const notes = matching
    .filter((run) => !isFirstAttempt(run))
    .map((run) => `run ${run.id} is attempt ${run.run_attempt}`);
  const firstAttempts = matching.filter(isFirstAttempt);
  for (const run of firstAttempts.filter(isSuccessful)) {
    const { artifacts, problems } = await source.profiles(run);
    if (artifacts) {
      return {
        mode: "reuse",
        runId: String(run.id),
        runUrl: run.html_url,
        artifacts,
        reason: `Run ${run.id} trained tree ${shortSha(releaseTree)} of the release commit.`,
      };
    }
    notes.push(`run ${run.id} has ${problems.join(", ")}`);
  }
  if (firstAttempts.some(isRunning)) return null;
  if (matching.length > 0) {
    const failed = firstAttempts
      .filter((run) => !isSuccessful(run))
      .map((run) => `run ${run.id} ended as ${run.conclusion}`);
    return train(`No usable run: ${[...failed, ...notes].join("; ")}.`);
  }
  if (candidates.length === 0) return train(`No ${WORKFLOW_FILE} run exists for ${branch}.`);
  return train(
    `No ${WORKFLOW_FILE} run of ${branch} trained tree ${shortSha(releaseTree)} of the release commit.`,
  );
};

const ZIP_END = 0x06054b50;
const ZIP_DIRECTORY_ENTRY = 0x02014b50;
const ZIP_LOCAL_HEADER = 0x04034b50;
const ZIP_END_SIZE = 22;
const ZIP_MAX_COMMENT = 0xffff;
const ZIP64_MARKER = 0xffffffff;
const ZIP_STORED = 0;
const ZIP_DEFLATED = 8;

/** Returns the offset of the end record of a zip archive. */
const zipEndOffset = (archive) => {
  const last = archive.length - ZIP_END_SIZE;
  for (let offset = last; offset >= 0 && offset >= last - ZIP_MAX_COMMENT; offset -= 1) {
    if (archive.readUInt32LE(offset) === ZIP_END) return offset;
  }
  throw new Error("the artifact is not a zip archive");
};

/** Returns the directory entries of a zip archive with the given name. */
const zipEntries = (archive, name) => {
  const end = zipEndOffset(archive);
  const count = archive.readUInt16LE(end + 10);
  let offset = archive.readUInt32LE(end + 16);
  const found = [];
  for (let index = 0; index < count; index += 1) {
    if (offset + 46 > archive.length || archive.readUInt32LE(offset) !== ZIP_DIRECTORY_ENTRY) {
      throw new Error("the zip directory is damaged");
    }
    const nameLength = archive.readUInt16LE(offset + 28);
    const entryName = archive.toString("utf8", offset + 46, offset + 46 + nameLength);
    if (entryName === name) {
      found.push({
        flags: archive.readUInt16LE(offset + 8),
        method: archive.readUInt16LE(offset + 10),
        crc: archive.readUInt32LE(offset + 16),
        compressedSize: archive.readUInt32LE(offset + 20),
        size: archive.readUInt32LE(offset + 24),
        localOffset: archive.readUInt32LE(offset + 42),
      });
    }
    offset +=
      46 + nameLength + archive.readUInt16LE(offset + 30) + archive.readUInt16LE(offset + 32);
  }
  return found;
};

/**
 * Returns the content of the one entry with the given name in a zip archive.
 * Throws for a damaged archive, a zip64 entry, an encrypted entry, or a
 * content that fails its size or CRC check.
 */
export const zipEntry = (archive, name) => {
  const entries = zipEntries(archive, name);
  if (entries.length !== 1)
    throw new Error(`the artifact has ${entries.length} files named ${name}`);
  const [entry] = entries;
  if ([entry.compressedSize, entry.size, entry.localOffset].includes(ZIP64_MARKER)) {
    throw new Error(`${name} is a zip64 entry`);
  }
  if (entry.flags & 1) throw new Error(`${name} is encrypted`);
  const local = entry.localOffset;
  if (local + 30 > archive.length || archive.readUInt32LE(local) !== ZIP_LOCAL_HEADER) {
    throw new Error("the zip entry header is damaged");
  }
  const start = local + 30 + archive.readUInt16LE(local + 26) + archive.readUInt16LE(local + 28);
  const data = archive.subarray(start, start + entry.compressedSize);
  if (data.length !== entry.compressedSize) throw new Error(`${name} is truncated`);
  let content;
  if (entry.method === ZIP_STORED) content = data;
  else if (entry.method === ZIP_DEFLATED) content = inflateRawSync(data);
  else throw new Error(`${name} uses zip method ${entry.method}`);
  if (content.length !== entry.size || crc32(content) !== entry.crc) {
    throw new Error(`${name} fails its size or CRC check`);
  }
  return content;
};

const SHA256_DIGEST = /^sha256:([0-9a-f]{64})$/u;

/** Throws when the archive does not match the digest that GitHub stores. */
const checkDigest = (archive, digest, id) => {
  if (digest === null) return;
  const expected = SHA256_DIGEST.exec(digest)?.[1];
  if (!expected) throw new Error(`artifact ${id} has an unknown digest ${digest}`);
  const actual = createHash("sha256").update(archive).digest("hex");
  if (actual !== expected) throw new Error(`artifact ${id} does not match its digest`);
};

/**
 * Downloads each planned artifact by its ID and writes the profile to
 * `<stageDir>/<target>/fallow.profdata`. Returns the reuse plan when every
 * profile is staged, else a train plan. `stageDir` must be absent or empty.
 */
export const stageProfiles = async ({ plan, download, stageDir }) => {
  try {
    await mkdir(stageDir, { recursive: true });
    if ((await readdir(stageDir)).length > 0) throw new Error(`${stageDir} is not empty`);
    for (const { target, id, digest } of plan.artifacts) {
      const archive = Buffer.from(await download(id));
      checkDigest(archive, digest, id);
      const profile = zipEntry(archive, PROFILE_FILE);
      if (profile.length === 0) throw new Error(`artifact ${id} has an empty ${PROFILE_FILE}`);
      await mkdir(join(stageDir, target));
      await writeFile(join(stageDir, target, PROFILE_FILE), profile);
    }
    return plan;
  } catch (error) {
    return train(`Run ${plan.runId} matches, but its profiles failed to stage: ${error.message}`);
  }
};

/**
 * Returns the plan for the PGO profiles of a release.
 *
 * `api.get(path)` returns the parsed JSON of a GitHub REST path or throws.
 * `download(artifactId)` returns the zip archive of an artifact or throws.
 * `clock.now()` returns milliseconds and `clock.sleep(ms)` waits.
 */
export const planPgo = async ({
  pgo,
  tag,
  sha,
  repo,
  targets,
  api,
  download,
  stageDir,
  clock,
  waitMs,
  pollMs,
  log = () => {},
}) => {
  if (!pgo) return OFF_PLAN;
  const branch = releaseBranch(tag);
  const deadline = clock.now() + waitMs;
  const source = planSource({ api, repo, branch, targets });
  let plan;
  try {
    const releaseTree = await source.treeOf(sha);
    if (!releaseTree) return train(`The release commit ${shortSha(sha)} has no tree.`);
    for (;;) {
      const candidates = await source.trainingRuns();
      const matching = await source.withTree(candidates, releaseTree);
      plan = await planFromRuns({ source, candidates, matching, branch, releaseTree });
      if (plan) break;
      const running = matching.filter(isFirstAttempt).find(isRunning);
      const remaining = deadline - clock.now();
      if (remaining <= 0) return train(`Run ${running.id} did not finish within the wait limit.`);
      log(`Waiting for run ${running.id} (${running.status}) of ${branch}.`);
      await clock.sleep(Math.min(pollMs, remaining));
    }
  } catch (error) {
    return train(`The GitHub API failed: ${error.message}`);
  }
  if (plan.mode !== "reuse") return plan;
  return stageProfiles({ plan, download, stageDir });
};

const NUMERIC_OPTIONS = { "wait-minutes": "waitMinutes", "poll-seconds": "pollSeconds" };
/** Each string option, its check, and the error text for a failed check. */
const STRING_CHECKS = [
  [
    "tag",
    (value) => parseReleaseTag(value) !== null,
    "must match vMAJOR.MINOR.PATCH or vMAJOR.MINOR.PATCH-rc.N",
  ],
  ["sha", (value) => SHA.test(value), "must be a full commit SHA"],
  ["pgo", (value) => value === "true" || value === "false", "must be true or false"],
  ["repo", (value) => REPO.test(value), "must be owner/name"],
  ["stage-dir", (value) => value !== "", "must name a directory"],
];

/** Parses and checks the command line. Throws on an invalid value. */
export const parseOptions = (args, env = process.env) => {
  const { values } = parseArgs({
    args,
    options: {
      tag: { type: "string" },
      sha: { type: "string" },
      pgo: { type: "string" },
      targets: { type: "string" },
      "stage-dir": { type: "string" },
      "wait-minutes": { type: "string", default: "75" },
      "poll-seconds": { type: "string", default: "60" },
      repo: { type: "string", default: env.GITHUB_REPOSITORY },
    },
    strict: true,
  });
  for (const [name, valid, message] of STRING_CHECKS) {
    if (!valid(values[name] ?? "")) throw new Error(`--${name} ${message}`);
  }
  const targets = (values.targets ?? "").split(",").filter(Boolean);
  if (targets.length === 0 || !targets.every((target) => TARGET.test(target))) {
    throw new Error("--targets must list target triples");
  }
  const options = {
    tag: values.tag,
    sha: values.sha,
    pgo: values.pgo === "true",
    repo: values.repo,
    stageDir: values["stage-dir"],
  };
  for (const [name, key] of Object.entries(NUMERIC_OPTIONS)) {
    const value = Number(values[name]);
    if (!Number.isFinite(value) || value < 0) throw new Error(`--${name} must be a number >= 0`);
    options[key] = value;
  }
  return { ...options, targets };
};

const isRetryableStatus = (status) => status === 429 || status >= 500;

/**
 * Sends one GET request and retries network errors, HTTP 429 and HTTP 5xx.
 * Fetch follows the redirect of an artifact download to the storage host
 * and drops the Authorization header on the way.
 */
const githubGet = async (token, path, timeoutMs) => {
  const base = process.env.GITHUB_API_URL ?? "https://api.github.com";
  const url = `${base}/${path}`;
  for (let attempt = 1; ; attempt += 1) {
    let response;
    try {
      response = await fetch(url, {
        headers: {
          Accept: "application/vnd.github+json",
          Authorization: `Bearer ${token}`,
          "X-GitHub-Api-Version": "2022-11-28",
        },
        signal: AbortSignal.timeout(timeoutMs),
      });
    } catch (error) {
      if (attempt >= API_ATTEMPTS) throw error;
      await sleep(API_RETRY_MS);
      continue;
    }
    if (response.ok) return response;
    const error = new Error(`GET ${path} returned HTTP ${response.status}`);
    if (!isRetryableStatus(response.status) || attempt >= API_ATTEMPTS) throw error;
    await sleep(API_RETRY_MS);
  }
};

/** A GitHub REST client for the plan. */
const githubApi = (token, repo) => ({
  async get(path) {
    return (await githubGet(token, path, FETCH_TIMEOUT_MS)).json();
  },
  async download(artifactId) {
    const path = `repos/${repo}/actions/artifacts/${artifactId}/zip`;
    const response = await githubGet(token, path, DOWNLOAD_TIMEOUT_MS);
    return Buffer.from(await response.arrayBuffer());
  },
});

const summaryOf = (plan) => {
  const lines = [`### PGO profile plan`, "", `Mode: \`${plan.mode}\`. ${plan.reason}`];
  if (plan.runUrl) lines.push("", `Profile source: ${plan.runUrl}`);
  for (const { target, id } of plan.artifacts ?? []) {
    lines.push(`- \`${target}\`: artifact ${id}`);
  }
  return `${lines.join("\n")}\n`;
};

const planFromCommandLine = async (options) => {
  if (!options.pgo) return OFF_PLAN;
  const token = process.env.GITHUB_TOKEN ?? process.env.GH_TOKEN;
  if (!token) return train("No GitHub token is set.");
  const api = githubApi(token, options.repo);
  return planPgo({
    ...options,
    api,
    download: (artifactId) => api.download(artifactId),
    clock: { now: () => Date.now(), sleep },
    waitMs: options.waitMinutes * 60_000,
    pollMs: options.pollSeconds * 1_000,
    log: (line) => console.log(line),
  });
};

const main = async () => {
  const plan = await planFromCommandLine(parseOptions(process.argv.slice(2)));
  console.log(`PGO mode: ${plan.mode}. ${plan.reason}`);
  if (process.env.GITHUB_OUTPUT) {
    const artifactIds = (plan.artifacts ?? []).map(({ id }) => id).join(",");
    appendFileSync(
      process.env.GITHUB_OUTPUT,
      `mode=${plan.mode}\nrun-id=${plan.runId ?? ""}\nartifact-ids=${artifactIds}\n`,
    );
  }
  if (process.env.GITHUB_STEP_SUMMARY) {
    appendFileSync(process.env.GITHUB_STEP_SUMMARY, summaryOf(plan));
  }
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
  main().catch((error) => {
    console.error(`::error::${error.message}`);
    process.exitCode = 1;
  });
}
