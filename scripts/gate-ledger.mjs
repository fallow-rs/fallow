// Prints one line per gate for a time window: how often the gate failed, and
// what the next run of the same gate did.
//
// The CI half reads the runs of ci.yml with `gh`. It caches them per day in
// <git common dir>/gate-ledger, so a second run makes few requests.
// The local half reads <git common dir>/gate-ledger/log.tsv, which the git
// hooks and the Claude guards write through scripts/gate-log.sh.
// With both halves, the script also compares the CI result of pull requests
// that had a complete set of receipts with the result of the others.
// See docs/development/quality-gates.md#gate-ledger.

import { execFile, execFileSync } from "node:child_process";
import { mkdirSync, readFileSync, realpathSync, renameSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs, promisify } from "node:util";

import { ledgerFolder, readLog, requiredGates } from "./lib/gate-log.mjs";
import { parseNonNegativeInt, parsePositiveInt } from "./lib/options.mjs";
import { compareReceipts, formatComparison } from "./lib/receipt-comparison.mjs";

const USAGE = `Usage: node scripts/gate-ledger.mjs [--days 30 | --since YYYY-MM-DD [--until YYYY-MM-DD]]
       [--only ci|local] [--min 0] [--repo owner/name] [--refresh] [--json]

--since and --until are UTC days, and both are part of the window.
--min hides the gates that fired and were skipped less often in total.
--refresh reads the CI runs again and replaces the cache.`;

const DAY_MS = 86_400_000;
const PAGE_SIZE = 100;
const PARALLEL_DAYS = 4;
// The cost of a query grows with runs x jobs, and all sessions of a user share
// the GraphQL budget. Few runs have more failed jobs than this, and those runs
// get a query of their own.
const RUNS_PER_QUERY = 20;
const JOBS_PER_RUN = 15;
const MAX_JOBS_PER_RUN = 100;
// GitHub returns at most 1000 runs for one filter, so a busier day is cut.
const MAX_RUNS_PER_DAY = 1000;
// A rerun changes the result of an old run. Most reruns start within two days.
const SETTLED_AFTER_MS = 2 * DAY_MS;
// The job that only repeats the result of the other jobs.
const SUMMARY_JOB = "CI";
const MAIN = "main";
const COMPLETE = new Set(["success", "failure"]);

const run = promisify(execFile);

const day = (time) => new Date(time).toISOString().slice(0, 10);

const parseDay = (name, value) => {
  const time = Date.parse(`${value}T00:00:00Z`);
  if (!/^\d{4}-\d{2}-\d{2}$/u.test(value) || Number.isNaN(time) || day(time) !== value)
    throw new Error(`${name} must be a date such as 2026-11-28`);
  return time;
};

/** Reads the arguments. The window is `[since, until)` in milliseconds. */
export const parseArguments = (argv, now = Date.now()) => {
  const { values } = parseArgs({
    args: argv,
    options: {
      days: { type: "string" },
      since: { type: "string" },
      until: { type: "string" },
      only: { type: "string" },
      min: { type: "string", default: "0" },
      repo: { type: "string" },
      refresh: { type: "boolean", default: false },
      json: { type: "boolean", default: false },
      help: { type: "boolean", short: "h", default: false },
    },
  });
  if (values.days !== undefined && values.since !== undefined)
    throw new Error("--days and --since exclude each other");
  if (values.only !== undefined && !["ci", "local"].includes(values.only))
    throw new Error("--only must be ci or local");
  const until = values.until === undefined ? now : parseDay("--until", values.until) + DAY_MS;
  const days = parsePositiveInt("--days", values.days ?? 30);
  const since =
    values.since === undefined
      ? parseDay("--until", day(until - 1)) - (days - 1) * DAY_MS
      : parseDay("--since", values.since);
  if (since >= until) throw new Error("--since must not be after --until");
  return { ...values, min: parseNonNegativeInt("--min", values.min), since, until };
};

/** The UTC days of a window, as `YYYY-MM-DD`. */
export const daysOf = ({ since, until }) => {
  const days = [];
  for (let time = since; time < until; time += DAY_MS) days.push(day(time));
  return days;
};

const emptyRow = (gate) => ({
  gate,
  runs: 0,
  fired: 0,
  fixed: 0,
  flaky: 0,
  again: 0,
  open: 0,
  skipped: 0,
});

const rowOf = (rows, gate) => {
  if (!rows.has(gate)) rows.set(gate, emptyRow(gate));
  return rows.get(gate);
};

const groupBy = (items, key) => {
  const groups = new Map();
  for (const item of items) {
    const name = key(item);
    if (!groups.has(name)) groups.set(name, []);
    groups.get(name).push(item);
  }
  return groups;
};

const ranked = (rows) =>
  [...rows.values()].toSorted(
    (a, b) => b.fired - a.fired || b.skipped - a.skipped || a.gate.localeCompare(b.gate),
  );

/** What happened after gate `gate` failed in the first attempt of `runs[index]`. */
const ciOutcome = (runs, index, gate) => {
  const current = runs[index];
  if (current.attempt > 1 && !current.failedLast.includes(gate)) return "flaky";
  const next = runs.slice(index + 1).find(({ conclusion }) => COMPLETE.has(conclusion));
  if (next === undefined) return "open";
  if (next.sha === current.sha) return next.failedFirst.includes(gate) ? "again" : "flaky";
  return next.failedFirst.includes(gate) ? "again" : "fixed";
};

/**
 * Counts the outcomes per CI gate. Each run holds `branch`, `sha`, `created`,
 * `conclusion`, `attempt`, and the gates that failed in the first attempt
 * (`failedFirst`) and in the last one (`failedLast`).
 */
export const summarizeCi = (runs) => {
  const rows = new Map();
  let red = 0;
  for (const branchRuns of groupBy(runs, ({ branch }) => branch).values()) {
    const ordered = branchRuns.toSorted((a, b) => a.created.localeCompare(b.created));
    for (const [index, { failedFirst }] of ordered.entries()) {
      if (failedFirst.length > 0) red += 1;
      for (const gate of failedFirst) {
        const row = rowOf(rows, gate);
        row.fired += 1;
        row[ciOutcome(ordered, index, gate)] += 1;
      }
    }
  }
  return { runs: runs.length, red, gates: ranked(rows) };
};

const localOutcome = (lines, index) => {
  const next = lines.slice(index + 1).find(({ result }) => ["pass", "fail"].includes(result));
  if (next === undefined) return "open";
  if (next.result === "fail") return "again";
  // Before a commit and in a guard, the same HEAD can hold other changes. Only
  // a push gate checks the commit itself.
  const flaky = next.gate.startsWith("pre-push/") && next.commit === lines[index].commit;
  return flaky ? "flaky" : "fixed";
};

/** Counts the outcomes and the skips per local gate, and the skips per reason. */
export const summarizeLocal = (lines) => {
  const rows = new Map();
  const reasons = new Map();
  const streams = groupBy(lines, ({ gate, worktree }) => `${gate}\t${worktree}`);
  for (const stream of streams.values()) {
    for (const [index, { gate, result, reason }] of stream.entries()) {
      const row = rowOf(rows, gate);
      if (result === "pass" || result === "fail") row.runs += 1;
      if (result === "fail") {
        row.fired += 1;
        row[localOutcome(stream, index)] += 1;
      }
      if (result === "skip") {
        row.skipped += 1;
        const key = `${gate}\t${reason}`;
        reasons.set(key, (reasons.get(key) ?? 0) + 1);
      }
    }
  }
  return {
    lines: lines.length,
    gates: ranked(rows),
    skips: [...reasons]
      .map(([key, count]) => ({ gate: key.split("\t")[0], reason: key.split("\t")[1], count }))
      .toSorted((a, b) => b.count - a.count),
  };
};

const mapLimited = async (items, limit, worker) => {
  const results = Array.from({ length: items.length });
  let next = 0;
  const lane = async () => {
    while (next < items.length) {
      const index = next;
      next += 1;
      results[index] = await worker(items[index]);
    }
  };
  await Promise.all(Array.from({ length: Math.min(limit, items.length) }, lane));
  return results;
};

const GH_ATTEMPTS = 3;

const gh = async (args) => {
  for (let attempt = 1; ; attempt += 1) {
    try {
      const { stdout } = await run("gh", ["api", ...args], { maxBuffer: 64 * 1024 * 1024 });
      return JSON.parse(stdout);
    } catch (error) {
      const text = `${error.stderr ?? ""}`;
      if (/rate limit/iu.test(text))
        throw new Error(
          "GitHub refused a request because of the rate limit. The cache keeps the days that are complete. `gh api rate_limit` shows the reset time. Run the command again after it.",
          { cause: error },
        );
      if (attempt === GH_ATTEMPTS || !/HTTP 5\d\d|timeout|EOF/u.test(text)) throw error;
    }
  }
};

const fetchRuns = async (repo, date) => {
  const runs = [];
  for (let page = 1; ; page += 1) {
    const query = `created=${date}&per_page=${PAGE_SIZE}&page=${page}`;
    const body = await gh([`repos/${repo}/actions/workflows/ci.yml/runs?${query}`]);
    if (body.total_count > MAX_RUNS_PER_DAY)
      throw new Error(
        `${date} has more than ${MAX_RUNS_PER_DAY} CI runs, and GitHub hides the rest`,
      );
    runs.push(...body.workflow_runs);
    if (body.workflow_runs.length < PAGE_SIZE) break;
  }
  return runs
    .filter(({ event, head_branch: branch }) =>
      event === "push" ? branch === MAIN : event === "pull_request",
    )
    .map((item) => ({
      id: item.id,
      node: item.node_id,
      event: item.event,
      branch: `${item.head_repository?.full_name ?? ""}:${item.head_branch}`,
      sha: item.head_sha,
      created: item.created_at,
      conclusion: item.conclusion,
      attempt: item.run_attempt,
      lastAttemptStart: item.run_started_at,
    }));
};

// `ALL` holds the jobs of every attempt. `LATEST` holds the newest run of each
// job, so a failed job that no rerun started again is in both.
const JOBS_QUERY = `query($ids:[ID!]!,$jobs:Int!){nodes(ids:$ids){... on WorkflowRun{id checkSuite{
  all:checkRuns(first:$jobs,filterBy:{checkType:ALL,conclusions:[FAILURE]}){totalCount nodes{
    databaseId name startedAt steps(first:100){nodes{name conclusion}}}}
  latest:checkRuns(first:$jobs,filterBy:{checkType:LATEST,conclusions:[FAILURE]}){
    nodes{databaseId}}}}}}`;

/** Names a gate after its job and the first step that failed, without the shard number. */
export const gateName = ({ name, steps }) => {
  const step = steps.nodes.find(({ conclusion }) => conclusion === "FAILURE");
  return `${name.replace(/\s*\(\d+\/\d+\)/u, "")} / ${step?.name ?? "no step"}`;
};

/** Splits the failed jobs of a run into those of the first and of the last attempt. */
export const failedGates = ({ attempt, lastAttemptStart }, { all, latest }) => {
  const failed = all.nodes.filter(({ name }) => name !== SUMMARY_JOB);
  const names = (jobs) => [...new Set(jobs.map(gateName))];
  const newest = new Set(latest.nodes.map(({ databaseId }) => databaseId));
  const beforeLastAttempt = ({ startedAt }) =>
    attempt === 1 || Date.parse(startedAt) < Date.parse(lastAttemptStart);
  return {
    failedFirst: names(failed.filter(beforeLastAttempt)),
    failedLast: names(failed.filter(({ databaseId }) => newest.has(databaseId))),
  };
};

const NO_FAILED_JOBS = { all: { nodes: [] }, latest: { nodes: [] } };

// A cancelled run can hold a failed job, because a new push stops the rest.
const canHoldFailure = ({ conclusion, attempt }) => conclusion !== "success" || attempt > 1;

const fetchFailedJobs = async (nodeIds, jobs) => {
  const ids = nodeIds.flatMap((id) => ["-f", `ids[]=${id}`]);
  const body = await gh(["graphql", "-f", `query=${JOBS_QUERY}`, "-F", `jobs=${jobs}`, ...ids]);
  return body.data.nodes;
};

const addFailedGates = async (runs) => {
  const candidates = runs.filter(canHoldFailure).map(({ node }) => node);
  const failedJobs = new Map();
  for (let index = 0; index < candidates.length; index += RUNS_PER_QUERY) {
    const batch = candidates.slice(index, index + RUNS_PER_QUERY);
    for (const { id, checkSuite } of await fetchFailedJobs(batch, JOBS_PER_RUN))
      failedJobs.set(id, checkSuite);
  }
  for (const [id, { all }] of failedJobs) {
    if (all.totalCount <= JOBS_PER_RUN) continue;
    const [full] = await fetchFailedJobs([id], MAX_JOBS_PER_RUN);
    failedJobs.set(id, full.checkSuite);
  }
  return runs.map(({ node, lastAttemptStart, ...item }) => ({
    ...item,
    ...failedGates({ ...item, lastAttemptStart }, failedJobs.get(node) ?? NO_FAILED_JOBS),
  }));
};

const readJson = (path) => {
  try {
    return JSON.parse(readFileSync(path, "utf8"));
  } catch {
    return null;
  }
};

const writeAtomic = (path, value) => {
  const temporary = `${path}.${process.pid}.tmp`;
  writeFileSync(temporary, JSON.stringify(value));
  renameSync(temporary, path);
};

const readCi = async (options, ledgerDir) => {
  const repo =
    options.repo ?? (await gh(["repos/{owner}/{repo}", "--jq", "{name:.full_name}"])).name;
  const cache = join(ledgerDir, "ci", repo.replace("/", "-"));
  mkdirSync(cache, { recursive: true });
  // Each day goes to the cache on its own, so a run that the rate limit stops
  // keeps the days that it finished.
  const days = await mapLimited(daysOf(options), PARALLEL_DAYS, async (date) => {
    const path = join(cache, `${date}.json`);
    const cached = options.refresh ? null : readJson(path);
    if (cached !== null) return cached;
    const runs = await addFailedGates(await fetchRuns(repo, date));
    if (Date.now() - Date.parse(date) - DAY_MS > SETTLED_AFTER_MS) writeAtomic(path, runs);
    return runs;
  });
  const runs = days.flat().filter(({ created }) => Date.parse(created) < options.until);
  const pullRequestRuns = runs.filter(({ event }) => event === "pull_request");
  const report = {
    repo,
    pullRequests: summarizeCi(pullRequestRuns),
    main: summarizeCi(runs.filter(({ event }) => event === "push")),
  };
  return { report, pullRequestRuns };
};

const summarizeWindow = ({ since, until }, lines) => {
  const inWindow = ({ time }) => Date.parse(time) >= since && Date.parse(time) < until;
  return summarizeLocal(lines.filter(inWindow));
};

/**
 * The required gates of the commit of a CI run. Git removes the commits of a
 * merged branch after some time. The gates then come from the last commit
 * before the CI run in the history of HEAD, so a later change of hk.pkl does
 * not change the result of an old run.
 */
const gatesOfRun = ({ sha, created }) => {
  const git = (...args) => execFileSync("git", args, { encoding: "utf8", stdio: "pipe" });
  try {
    return requiredGates(git("show", `${sha}:hk.pkl`));
  } catch {
    const before = git("rev-list", "--max-count=1", `--before=${created}`, "HEAD").trim();
    return requiredGates(git("show", `${before}:hk.pkl`));
  }
};

const COUNTS = ["fired", "fixed", "flaky", "again", "open"];

/** Formats rows as aligned lines, with only the gates that fired or were skipped `min` times. */
const formatRows = (gates, columns, min) => {
  const shown = gates.filter(({ fired, skipped }) => fired + skipped >= min);
  const width = Math.max(0, ...shown.map(({ gate }) => gate.length));
  return shown.map(
    (row) =>
      `  ${row.gate.padEnd(width)}  ` +
      columns.map((column) => `${column} ${String(row[column]).padStart(4)}`).join("   "),
  );
};

const ciLines = (title, half, min) => [
  `${title}: ${half.runs} runs, ${half.red} with a failed gate in the first attempt`,
  ...formatRows(half.gates, COUNTS, min),
  "",
];

const printText = ({ window, ci, local, receipts }, { min }) => {
  const lines = [`Gate ledger, ${window.since} to ${window.until} (UTC, both days included)`, ""];
  if (ci) {
    lines.push(...ciLines(`CI on pull requests of ${ci.repo}`, ci.pullRequests, min));
    lines.push(...ciLines(`CI on pushes to ${MAIN}`, ci.main, min));
  }
  if (local) {
    lines.push(`Local gates of this clone: ${local.lines} log lines`);
    lines.push(...formatRows(local.gates, ["runs", ...COUNTS, "skipped"], min));
    if (local.skips.length > 0) lines.push("", "Skips by reason");
    for (const { gate, reason, count } of local.skips)
      lines.push(`  ${String(count).padStart(4)}  ${gate}  ${reason}`);
  }
  if (receipts) lines.push("", ...formatComparison(receipts));
  console.log(lines.join("\n").trimEnd());
};

const main = async (options) => {
  const ledgerDir = ledgerFolder();
  const window = { since: day(options.since), until: day(options.until - 1) };
  const report = { window };
  const ci = options.only === "local" ? null : await readCi(options, ledgerDir);
  const lines = options.only === "ci" ? null : readLog(ledgerDir);
  if (ci) report.ci = ci.report;
  if (lines) report.local = summarizeWindow(options, lines);
  if (ci && lines) report.receipts = compareReceipts(ci.pullRequestRuns, lines, gatesOfRun);
  if (options.json) console.log(JSON.stringify(report, null, 2));
  else printText(report, options);
};

// `process.argv[1]` keeps symlinks while Node realpaths the ESM entry, so
// compare real paths. An unresolvable value means this module was imported.
const realPathOrNull = (value) => {
  try {
    return value === undefined ? null : realpathSync(value);
  } catch {
    return null;
  }
};

if (realPathOrNull(process.argv[1]) === realpathSync(fileURLToPath(import.meta.url))) {
  try {
    const options = parseArguments(process.argv.slice(2));
    if (options.help) console.log(USAGE);
    else await main(options);
  } catch (error) {
    console.error(`gate-ledger: ${error.message}`);
    process.exitCode = 1;
  }
}
