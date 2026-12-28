// Compares the CI result of pull requests that had a complete set of passed
// receipts with the result of the others.
// See docs/development/quality-gates.md#receipts-and-the-ci-result.

import { receiptsOf, summaryOf } from "./gate-log.mjs";

// With 200 pull requests in each group, a test at the 5% level finds a drop of
// the CI failure rate from 20% to 10% in 80% of the cases.
const MIN_PULL_REQUESTS = 200;
const Z_95 = 1.96;

const COMPLETE_RUN = new Set(["success", "failure"]);

/** The time of the first line that has a tree state, or null. */
const receiptsSince = (lines) =>
  lines
    .filter(({ tree }) => tree !== "")
    .map(({ time }) => time)
    .toSorted()[0] ?? null;

/** The first complete CI run of each pull request branch since `since`. */
const firstRuns = (runs, since) => {
  const first = new Map();
  const complete = runs.filter(
    ({ conclusion, created }) => COMPLETE_RUN.has(conclusion) && created >= since,
  );
  for (const run of complete.toSorted((a, b) => a.created.localeCompare(b.created)))
    if (!first.has(run.branch)) first.set(run.branch, run);
  return [...first.values()];
};

/** The group of a CI run, or null when the push came from a checkout that writes no tree state. */
const groupOf = (run, lines, gatesOf) => {
  // A run of a gate after the CI run started did not support the push.
  const own = lines.filter(({ commit, time }) => commit === run.sha && time <= run.created);
  const pushLines = own.filter(({ gate }) => gate.startsWith("pre-push/"));
  if (pushLines.length === 0) return "none";
  if (pushLines.every(({ tree, result }) => tree === "" && result !== "skip")) return null;
  const { passed, required } = summaryOf(receiptsOf(own, run.sha, gatesOf(run)));
  return passed === required ? "complete" : "incomplete";
};

/** The Wilson 95% interval of the share `failed / total`. */
const interval = ({ failed, total }) => {
  const share = failed / total;
  const z2 = Z_95 ** 2;
  const center = (share + z2 / (2 * total)) / (1 + z2 / total);
  const half =
    (Z_95 * Math.sqrt((share * (1 - share)) / total + z2 / (4 * total ** 2))) / (1 + z2 / total);
  return { share, low: center - half, high: center + half };
};

/** The Newcombe 95% interval of the difference between two shares, `a - b`. */
export const differenceOf = (a, b) => {
  const [first, second] = [interval(a), interval(b)];
  const share = first.share - second.share;
  return {
    share,
    low: share - Math.hypot(first.share - first.low, second.high - second.share),
    high: share + Math.hypot(first.high - first.share, second.share - second.low),
  };
};

const answerOf = ({ low, high }) => {
  if (high < 0) return "a complete set of receipts goes with fewer CI failures";
  if (low > 0) return "a complete set of receipts goes with more CI failures";
  return "inconclusive, because the interval holds 0";
};

/**
 * Counts the pull requests and the failed ones in three groups: `complete`
 * (each required gate has a passed receipt from before the CI run),
 * `incomplete`, and `none` (the log has no pre-push line for the commit). `others` is
 * the sum of the last two. `answer` stays null until `complete` and `others`
 * each have `needed` pull requests. `gatesOf` gives the required gates of
 * a CI run.
 */
export const compareReceipts = (runs, lines, gatesOf) => {
  const groups = {
    complete: { total: 0, failed: 0 },
    incomplete: { total: 0, failed: 0 },
    none: { total: 0, failed: 0 },
  };
  const since = receiptsSince(lines);
  for (const run of since === null ? [] : firstRuns(runs, since)) {
    const name = groupOf(run, lines, gatesOf);
    if (name === null) continue;
    const group = groups[name];
    group.total += 1;
    // The run can fail without a failed job, for example after a job timeout.
    if (run.conclusion === "failure" || run.failedFirst.length > 0) group.failed += 1;
  }
  const { complete, incomplete, none } = groups;
  const others = {
    total: incomplete.total + none.total,
    failed: incomplete.failed + none.failed,
  };
  const enough = Math.min(complete.total, others.total) >= MIN_PULL_REQUESTS;
  const difference = enough ? differenceOf(complete, others) : null;
  return {
    since,
    needed: MIN_PULL_REQUESTS,
    ...groups,
    others,
    difference,
    answer: difference === null ? null : answerOf(difference),
  };
};

const percent = (share) => `${(100 * share).toFixed(1)}%`;
const points = (share) => (100 * share).toFixed(1);

const groupLine = (label, { total, failed }) =>
  `  ${label.padEnd(10)}  pull requests ${String(total).padStart(4)}   failed ${String(failed).padStart(4)}` +
  (total === 0 ? "" : `   ${percent(failed / total)}`);

const conclusionOf = ({ difference, needed, answer }) => {
  if (difference === null)
    return `  No answer yet: "complete" and "others" each need ${needed} pull requests.`;
  const { share, low, high } = difference;
  return `  Difference ${points(share)} percentage points, 95% interval ${points(low)} to ${points(high)}: ${answer}.`;
};

export const formatComparison = (comparison) => {
  const { since, complete, incomplete, none, others } = comparison;
  if (since === null) return ["Receipts and the CI result: the local log has no receipt yet"];
  return [
    `Receipts and the first complete CI run of each pull request, since ${since}`,
    groupLine("complete", complete),
    groupLine("incomplete", incomplete),
    groupLine("none", none),
    groupLine("others", others),
    conclusionOf(comparison),
  ];
};
