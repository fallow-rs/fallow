// Decides whether a release must run its validation again.
//
// release-validation.yml runs on the head of the release pull request (branch
// `chore/release-v*`). That result is valid only for the same files. So the
// release reuses it only when a complete run tested a commit with the Git tree
// of the release commit. In all other cases the release runs validation.
//
// The plan looks at the runs of the workflow on the release tree, newest first,
// and the first run with a result decides:
//   - A run of another event or of another head repository does not count.
//   - A successful run that skipped a job (`ledger`, `check_size`) tested only
//     a part, and a skipped run tested nothing. Neither one counts.
//   - A complete run with the exact job set of the workflow file of the
//     release commit, each job successful in the last attempt, gives `reuse`.
//   - Every other run gives `run`: it failed, was cancelled or still runs.
//
// Usage: node scripts/release-validation-plan.mjs --sha <sha> [--repo owner/name]
// Token: GITHUB_TOKEN or GH_TOKEN (needs `actions: read` and `contents: read`).
//
// Output (GITHUB_OUTPUT):
//   mode=reuse   run-id=<id> of the run that proves the release tree
//   mode=run     the release runs validation
// An API error, a missing field or an unknown value gives mode=run.

import { appendFileSync } from "node:fs";
import { resolve } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

import { parseWorkflow } from "./lib/workflow-policy.mjs";

export const WORKFLOW_FILE = "release-validation.yml";
const WORKFLOW_PATH = `.github/workflows/${WORKFLOW_FILE}`;
/** The events whose run can test every job on the head commit. */
const PROOF_EVENTS = new Set(["pull_request", "workflow_dispatch"]);
const SHA = /^[0-9a-f]{40}$/u;
const REPO = /^[\w.-]+\/[\w.-]+$/u;
const MATRIX_VALUE = /\$\{\{\s*matrix\.([\w-]+)\s*\}\}/gu;
const PAGE_SIZE = 100;
const API_ATTEMPTS = 3;
const API_RETRY_MS = 5_000;
const FETCH_TIMEOUT_MS = 30_000;
const SHORT_SHA_LENGTH = 12;

const shortSha = (sha) => String(sha).slice(0, SHORT_SHA_LENGTH);

const isScalar = (value) => ["string", "number", "boolean"].includes(typeof value);

const isPlainObject = (value) =>
  value !== null && typeof value === "object" && !Array.isArray(value);

/** Orders runs by the start of their last attempt, so a rerun counts as new. */
const newestFirst = (a, b) =>
  Date.parse(b.run_started_at) - Date.parse(a.run_started_at) || Number(b.id) - Number(a.id);

const validate = (reason, rejected = []) => ({ mode: "run", reason, rejected });

/**
 * Returns the matrix legs of a job. The matrix has literal value lists, or only
 * an `include` list. Throws for every other form, because a wrong job list
 * could prove a release that one job did not test.
 */
const matrixLegs = (id, matrix) => {
  if (matrix === undefined) return [{}];
  if (!isPlainObject(matrix)) throw new Error(`the matrix of job ${id} is not literal`);
  const { include, ...axes } = matrix;
  const names = Object.keys(axes);
  if (include !== undefined) {
    const literal =
      Array.isArray(include) &&
      include.length > 0 &&
      include.every((leg) => isPlainObject(leg) && Object.values(leg).every(isScalar));
    if (names.length > 0 || !literal) {
      throw new Error(`the matrix of job ${id} is not a plain include list`);
    }
    return include;
  }
  let legs = [{}];
  for (const name of names) {
    const values = axes[name];
    if (name === "exclude" || !Array.isArray(values) || !values.every(isScalar)) {
      throw new Error(`the matrix key ${name} of job ${id} is not a literal list`);
    }
    legs = legs.flatMap((leg) => values.map((value) => ({ ...leg, [name]: value })));
  }
  if (legs.length === 0 || names.length === 0) throw new Error(`job ${id} has an empty matrix`);
  return legs;
};

const jobNames = (id, job) => {
  if (!isPlainObject(job) || job.uses !== undefined) throw new Error(`job ${id} has no steps`);
  const template = String(job.name ?? id);
  const names = matrixLegs(id, job.strategy?.matrix).map((leg) =>
    template.replace(MATRIX_VALUE, (text, key) => (Object.hasOwn(leg, key) ? leg[key] : text)),
  );
  // GitHub adds the matrix values to a name that does not use them, so the
  // real names of such a job differ from the template.
  if (names.some((name) => name.includes("${{")) || new Set(names).size !== names.length) {
    throw new Error(`the name of job ${id} does not resolve for each matrix leg`);
  }
  return names;
};

/** Returns the sorted names of every job that a complete run of the workflow has. */
export const expectedJobNames = (source) => {
  const { jobs } = parseWorkflow(source, WORKFLOW_PATH);
  if (!isPlainObject(jobs)) throw new Error(`${WORKFLOW_FILE} has no jobs`);
  const names = Object.entries(jobs).flatMap(([id, job]) => jobNames(id, job));
  if (names.length === 0) throw new Error(`${WORKFLOW_FILE} has no jobs`);
  if (new Set(names).size !== names.length) {
    throw new Error(`${WORKFLOW_FILE} gives two jobs the same name`);
  }
  return names.toSorted();
};

/** Returns why a run can never count for the release, or null when it can. */
const originProblem = (run, repo) => {
  if (String(run.path ?? "").split("@")[0] !== WORKFLOW_PATH) {
    return `it is a run of ${run.path ?? "an unknown workflow"}`;
  }
  if (run.repository?.full_name !== repo) return "it belongs to another repository";
  if (run.head_repository?.full_name !== repo) {
    return `its head repository is ${run.head_repository?.full_name ?? "unknown"}`;
  }
  if (!PROOF_EVENTS.has(run.event)) return `its event is ${run.event}`;
  return null;
};

/** Returns why the jobs of a run do not prove the tree, or null when they do. */
const jobsProblem = (run, listing, expected) => {
  const jobs = listing?.jobs;
  if (!Array.isArray(jobs) || listing.total_count !== jobs.length) {
    return "its job list is incomplete";
  }
  const unsuccessful = jobs.find(
    (job) => job.status !== "completed" || job.conclusion !== "success",
  );
  if (unsuccessful) {
    return `job "${unsuccessful.name}" is ${unsuccessful.conclusion ?? unsuccessful.status}`;
  }
  const foreign = jobs.find(
    (job) => job.run_attempt !== run.run_attempt || job.head_sha !== run.head_sha,
  );
  if (foreign) return `job "${foreign.name}" belongs to another attempt or commit`;
  const actual = jobs.map(({ name }) => name);
  const missing = expected.filter((name) => !actual.includes(name));
  if (missing.length > 0) return `it has no job "${missing.join('", "')}"`;
  const extra = actual.filter((name) => !expected.includes(name));
  if (extra.length > 0) return `it has the unexpected job "${extra.join('", "')}"`;
  if (actual.length !== expected.length) return "it has two jobs with the same name";
  return null;
};

/** A successful run with a skipped job tested only a part of the release. */
const isPartialRun = (listing) =>
  Array.isArray(listing?.jobs) && listing.jobs.some((job) => job.conclusion === "skipped");

/** The GitHub reads of the plan. */
const planSource = ({ api, repo }) => ({
  async treeOf(commitSha) {
    const commit = await api.get(`repos/${repo}/git/commits/${commitSha}`);
    if (!SHA.test(commit.tree?.sha ?? "")) throw new Error(`commit ${commitSha} has no tree`);
    return commit.tree.sha;
  },
  async workflowAt(commitSha) {
    const file = await api.get(`repos/${repo}/contents/${WORKFLOW_PATH}?ref=${commitSha}`);
    if (file.encoding !== "base64") throw new Error(`${WORKFLOW_PATH} has no base64 content`);
    return Buffer.from(file.content, "base64").toString("utf8");
  },
  async runs() {
    const { workflow_runs: runs } = await api.get(
      `repos/${repo}/actions/workflows/${WORKFLOW_FILE}/runs?per_page=${PAGE_SIZE}`,
    );
    if (!Array.isArray(runs)) throw new Error("the run list has no runs");
    const undated = runs.find((run) => Number.isNaN(Date.parse(run.run_started_at)));
    if (undated) throw new Error(`run ${undated.id} has no start time`);
    return runs.toSorted(newestFirst);
  },
  /** Returns the jobs of the last attempt of a run. */
  jobs: (run) =>
    api.get(
      `repos/${repo}/actions/runs/${run.id}/attempts/${run.run_attempt}/jobs?per_page=${PAGE_SIZE}`,
    ),
});

/**
 * Judges one run on the release tree. `proof` is true for a proof, and
 * `decides` is false for a run that says nothing about the complete tree.
 */
const judgeRun = async (run, source, expected) => {
  if (run.status !== "completed") return { decides: true, problem: `it is ${run.status}` };
  if (run.conclusion === "skipped") return { decides: false, problem: "it ran no job" };
  if (run.conclusion !== "success") {
    return { decides: true, problem: `it ended as ${run.conclusion}` };
  }
  const listing = await source.jobs(run);
  const problem = jobsProblem(run, listing, expected);
  return problem === null
    ? { decides: true, proof: true }
    : { decides: !isPartialRun(listing), problem };
};

const planFromRuns = async ({ source, repo, sha }) => {
  const releaseTree = await source.treeOf(sha);
  const expected = expectedJobNames(await source.workflowAt(sha));
  const rejected = [];
  const reject = (run, problem) => rejected.push(`Run ${run.id}: ${problem}.`);
  for (const run of await source.runs()) {
    const runTree = run.head_commit?.tree_id ?? (await source.treeOf(run.head_sha));
    if (runTree !== releaseTree) {
      reject(run, `it tested tree ${shortSha(runTree)}`);
      continue;
    }
    const origin = originProblem(run, repo);
    if (origin) {
      reject(run, origin);
      continue;
    }
    const { decides, proof, problem } = await judgeRun(run, source, expected);
    if (proof) {
      return {
        mode: "reuse",
        runId: String(run.id),
        runUrl: run.html_url,
        reason: `Run ${run.id} passed all ${expected.length} jobs on tree ${shortSha(releaseTree)} of the release commit.`,
        rejected,
      };
    }
    reject(run, problem);
    if (decides) {
      return validate(`Run ${run.id} is the newest run on the release tree: ${problem}.`, rejected);
    }
  }
  return validate(
    `No complete ${WORKFLOW_FILE} run tested tree ${shortSha(releaseTree)} of the release commit.`,
    rejected,
  );
};

/**
 * Returns the validation plan of a release commit.
 * `api.get(path)` returns the parsed JSON of a GitHub REST path or throws.
 */
export const planValidation = async ({ sha, repo, api }) => {
  try {
    return await planFromRuns({ source: planSource({ api, repo }), repo, sha });
  } catch (error) {
    return validate(`The proof could not be read: ${error.message}.`);
  }
};

/** Parses and checks the command line. Throws on an invalid value. */
export const parseOptions = (args, env = process.env) => {
  const { values } = parseArgs({
    args,
    options: {
      sha: { type: "string", default: "" },
      repo: { type: "string", default: env.GITHUB_REPOSITORY ?? "" },
    },
    strict: true,
  });
  if (!SHA.test(values.sha)) throw new Error("--sha must be a full commit SHA");
  if (!REPO.test(values.repo)) throw new Error("--repo must be owner/name");
  return { sha: values.sha, repo: values.repo };
};

const isRetryableStatus = (status) => status === 429 || status >= 500;

/** A GitHub REST client that retries network errors, HTTP 429 and HTTP 5xx. */
const githubApi = (token) => ({
  async get(path) {
    const base = process.env.GITHUB_API_URL ?? "https://api.github.com";
    for (let attempt = 1; ; attempt += 1) {
      let response;
      try {
        response = await fetch(`${base}/${path}`, {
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
      if (!isRetryableStatus(response.status) || attempt >= API_ATTEMPTS) {
        throw new Error(`GET ${path} returned HTTP ${response.status}`);
      }
      await sleep(API_RETRY_MS);
    }
  },
});

const summaryOf = (plan) => {
  const lines = ["### Release validation plan", "", `Mode: \`${plan.mode}\`. ${plan.reason}`];
  if (plan.runUrl) lines.push("", `Proof: ${plan.runUrl}`);
  return `${lines.join("\n")}\n`;
};

const main = async () => {
  const options = parseOptions(process.argv.slice(2));
  const token = process.env.GITHUB_TOKEN ?? process.env.GH_TOKEN;
  const plan = token
    ? await planValidation({ ...options, api: githubApi(token) })
    : validate("No GitHub token is set.");
  for (const line of plan.rejected) console.log(line);
  console.log(`Validation mode: ${plan.mode}. ${plan.reason}`);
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
