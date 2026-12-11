// Decides where a release gets its PGO profiles.
//
// pgo-release-profile.yml trains the PGO profiles on the head of the release
// pull request (branch `chore/release-<tag>`) before the release starts. A
// profile matches only a build with the same sources, toolchain and crate
// versions. So the release reuses those profiles only when the run trained a
// commit with the same tree as the release commit. In all other cases the
// release trains its own profiles.
//
// Usage: node scripts/pgo-release-plan.mjs --tag <vX.Y.Z> --sha <sha>
//        --pgo <true|false> --targets <triple,...> [--wait-minutes 75]
//        [--poll-seconds 60] [--repo owner/name]
// Token: GITHUB_TOKEN or GH_TOKEN (needs `actions: read` and `contents: read`).
//
// Output (GITHUB_OUTPUT):
//   mode=off     the `pgo` input is false
//   mode=reuse   run-id=<id> of a successful pgo-release-profile.yml run
//   mode=train   the release trains its own profiles
// An API error gives mode=train, because the release can always train.

import { appendFileSync } from "node:fs";
import { resolve } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

export const WORKFLOW_FILE = "pgo-release-profile.yml";
const WORKFLOW_PATH = `.github/workflows/${WORKFLOW_FILE}`;
/** The events that pgo-release-profile.yml accepts. */
const TRAINING_EVENTS = new Set(["pull_request", "workflow_dispatch"]);
const TAG = /^v\d+\.\d+\.\d+$/u;
const SHA = /^[0-9a-f]{40}$/u;
const TARGET = /^[a-z0-9_]+(?:-[a-z0-9_]+)+$/u;
const REPO = /^[\w.-]+\/[\w.-]+$/u;
const API_ATTEMPTS = 3;
const API_RETRY_MS = 5_000;
const FETCH_TIMEOUT_MS = 30_000;
const SHORT_SHA_LENGTH = 12;
const OFF_PLAN = Object.freeze({ mode: "off", reason: "The `pgo` input is false." });

export const releaseBranch = (tag) => `chore/release-${tag}`;

const shortSha = (sha) => String(sha).slice(0, SHORT_SHA_LENGTH);

const newestFirst = (a, b) =>
  String(b.created_at).localeCompare(String(a.created_at)) || Number(b.id) - Number(a.id);

const train = (reason) => ({ mode: "train", reason });

const isRunning = (run) => run.status !== "completed";

const isSuccessful = (run) => run.status === "completed" && run.conclusion === "success";

/** A run of the training workflow for the release branch of this repository. */
const isTrainingRun = (run, branch, repo) =>
  run.head_branch === branch &&
  TRAINING_EVENTS.has(run.event) &&
  run.head_repository?.full_name === repo &&
  (!run.path || run.path.startsWith(WORKFLOW_PATH));

/** The GitHub reads of the plan. It keeps each commit tree and artifact list. */
const planSource = ({ api, repo, branch, targets }) => {
  const trees = new Map();
  const missing = new Map();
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
    /** Returns the targets without a profile artifact in the run. */
    async missingProfiles(runId) {
      if (!missing.has(runId)) {
        const { artifacts = [] } = await api.get(
          `repos/${repo}/actions/runs/${runId}/artifacts?per_page=100`,
        );
        const names = new Set(artifacts.filter((a) => !a.expired).map((a) => a.name));
        missing.set(
          runId,
          targets.filter((target) => !names.has(`pgo-profile-${target}`)),
        );
      }
      return missing.get(runId);
    },
  };
};

/**
 * Returns the plan for one look at the runs, or null while a run of the
 * release tree runs and no finished run can be reused.
 */
const planFromRuns = async ({ source, candidates, matching, branch, releaseTree }) => {
  const notes = [];
  for (const run of matching.filter(isSuccessful)) {
    const absent = await source.missingProfiles(run.id);
    if (absent.length === 0) {
      return {
        mode: "reuse",
        runId: String(run.id),
        runUrl: run.html_url,
        reason: `Run ${run.id} trained tree ${shortSha(releaseTree)} of the release commit.`,
      };
    }
    notes.push(`run ${run.id} has no profile for ${absent.join(", ")}`);
  }
  if (matching.some(isRunning)) return null;
  if (matching.length > 0) {
    const failed = matching
      .filter((run) => !isSuccessful(run))
      .map((run) => `run ${run.id} ended as ${run.conclusion}`);
    return train(`No usable run: ${[...failed, ...notes].join("; ")}.`);
  }
  if (candidates.length === 0) return train(`No ${WORKFLOW_FILE} run exists for ${branch}.`);
  return train(
    `No ${WORKFLOW_FILE} run of ${branch} trained tree ${shortSha(releaseTree)} of the release commit.`,
  );
};

/**
 * Returns the plan for the PGO profiles of a release.
 *
 * `api.get(path)` returns the parsed JSON of a GitHub REST path or throws.
 * `clock.now()` returns milliseconds and `clock.sleep(ms)` waits.
 */
export const planPgo = async ({
  pgo,
  tag,
  sha,
  repo,
  targets,
  api,
  clock,
  waitMs,
  pollMs,
  log = () => {},
}) => {
  if (!pgo) return OFF_PLAN;
  const branch = releaseBranch(tag);
  const deadline = clock.now() + waitMs;
  const source = planSource({ api, repo, branch, targets });
  try {
    const releaseTree = await source.treeOf(sha);
    if (!releaseTree) return train(`The release commit ${shortSha(sha)} has no tree.`);
    for (;;) {
      const candidates = await source.trainingRuns();
      const matching = await source.withTree(candidates, releaseTree);
      const plan = await planFromRuns({ source, candidates, matching, branch, releaseTree });
      if (plan) return plan;
      const running = matching.find(isRunning);
      const remaining = deadline - clock.now();
      if (remaining <= 0) return train(`Run ${running.id} did not finish within the wait limit.`);
      log(`Waiting for run ${running.id} (${running.status}) of ${branch}.`);
      await clock.sleep(Math.min(pollMs, remaining));
    }
  } catch (error) {
    return train(`The GitHub API failed: ${error.message}`);
  }
};

const NUMERIC_OPTIONS = { "wait-minutes": "waitMinutes", "poll-seconds": "pollSeconds" };

/** Parses and checks the command line. Throws on an invalid value. */
export const parseOptions = (args, env = process.env) => {
  const { values } = parseArgs({
    args,
    options: {
      tag: { type: "string" },
      sha: { type: "string" },
      pgo: { type: "string" },
      targets: { type: "string" },
      "wait-minutes": { type: "string", default: "75" },
      "poll-seconds": { type: "string", default: "60" },
      repo: { type: "string", default: env.GITHUB_REPOSITORY },
    },
    strict: true,
  });
  if (!TAG.test(values.tag ?? "")) throw new Error("--tag must match vMAJOR.MINOR.PATCH");
  if (!SHA.test(values.sha ?? "")) throw new Error("--sha must be a full commit SHA");
  if (values.pgo !== "true" && values.pgo !== "false")
    throw new Error("--pgo must be true or false");
  if (!REPO.test(values.repo ?? "")) throw new Error("--repo must be owner/name");
  const targets = (values.targets ?? "").split(",").filter(Boolean);
  if (targets.length === 0 || !targets.every((target) => TARGET.test(target))) {
    throw new Error("--targets must list target triples");
  }
  const options = {
    tag: values.tag,
    sha: values.sha,
    pgo: values.pgo === "true",
    repo: values.repo,
  };
  for (const [name, key] of Object.entries(NUMERIC_OPTIONS)) {
    const value = Number(values[name]);
    if (!Number.isFinite(value) || value < 0) throw new Error(`--${name} must be a number >= 0`);
    options[key] = value;
  }
  return { ...options, targets };
};

const isRetryableStatus = (status) => status === 429 || status >= 500;

/** A GitHub REST client that retries network errors, HTTP 429 and HTTP 5xx. */
const githubApi = (token) => ({
  async get(path) {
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
          signal: AbortSignal.timeout(FETCH_TIMEOUT_MS),
        });
      } catch (error) {
        if (attempt >= API_ATTEMPTS) throw error;
        await sleep(API_RETRY_MS);
        continue;
      }
      if (response.ok) return response.json();
      const error = new Error(`GET ${path} returned HTTP ${response.status}`);
      if (!isRetryableStatus(response.status) || attempt >= API_ATTEMPTS) throw error;
      await sleep(API_RETRY_MS);
    }
  },
});

const summaryOf = (plan) => {
  const lines = [`### PGO profile plan`, "", `Mode: \`${plan.mode}\`. ${plan.reason}`];
  if (plan.runUrl) lines.push("", `Profile source: ${plan.runUrl}`);
  return `${lines.join("\n")}\n`;
};

const planFromCommandLine = async (options) => {
  if (!options.pgo) return OFF_PLAN;
  const token = process.env.GITHUB_TOKEN ?? process.env.GH_TOKEN;
  if (!token) return train("No GitHub token is set.");
  return planPgo({
    ...options,
    api: githubApi(token),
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
    appendFileSync(process.env.GITHUB_OUTPUT, `mode=${plan.mode}\nrun-id=${plan.runId ?? ""}\n`);
  }
  if (process.env.GITHUB_STEP_SUMMARY) {
    appendFileSync(process.env.GITHUB_STEP_SUMMARY, summaryOf(plan));
  }
};

const started = process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url);
if (started) {
  main().catch((error) => {
    console.error(`::error::${error.message}`);
    process.exitCode = 1;
  });
}
