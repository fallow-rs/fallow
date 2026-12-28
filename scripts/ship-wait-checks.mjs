#!/usr/bin/env node

// Wait until the checks of a pull request, or the workflow runs of a commit,
// are complete. Right after a push, GitHub can report no checks or only the
// first few, and "nothing pending" is then true too early. For a pull request,
// include queued workflows before they register any checks. Known optional
// workflows remain excluded in required-only mode.
// The --min-checks guard waits until at least that count of checks exists. For
// a commit, the runs that GitHub created are the expected set, and the wait
// ends when they stay complete for a short settle time. GitHub starts no
// pull_request workflow for a pull request that conflicts with its base, so
// with --pr the wait also stops when GitHub reports a conflict. With
// --commit and --follow <branch>, a cancelled run moves the wait to the
// newest commit of origin/<branch> when that commit contains the given
// commit. With --pr, a failed check that also fails on the base branch of
// the pull request gets its own exit code, so a ship step can wait for the
// fix on the base branch instead of a fix on the branch.
// GitHub does not start the workflows of a pull request from a fork until a
// maintainer approves them. Such a run is complete with the conclusion
// action_required and has no checks, so with --pr the wait stops at once
// instead of a pass on the checks of the other workflows. When a change touches
// the released skills, the wait prints the companion sync step: after a pass
// with --pr, and on any result with --commit.
// GitHub attaches the Dependabot update runs to the newest commit of the
// default branch. They test a dependency update and not the commit, so with
// --commit the wait reports them separately and does not wait for them.
// The CodeQL analysis of main takes an hour or more and is not a required
// check. With --commit, the wait reports an unfinished analysis separately too,
// but a failed analysis still fails the wait. With --pr, CodeQL has no exception.

import { spawnSync } from "node:child_process";
import { resolve } from "node:path";
import { setTimeout as sleepMs } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

import { RELEASED_SKILLS_ROOT } from "./released-skills.mjs";

/** The directory of the changelog fragments, with a trailing slash. */
const CHANGELOG_FRAGMENT_DIR = "changelog.d/";
/** The repository of the public user documentation. */
const PUBLIC_DOCS_REPO = "fallow-rs/docs";
const SKILLS_COMPANION_REPO = "fallow-rs/fallow-skills";
// The branch that `.github/workflows/skills-companion-sync.yml` pushes.
const SKILLS_SYNC_BRANCH = "sync-fallow-skills";
const PUBLIC_DOCS_STEP = `Check the pages of ${PUBLIC_DOCS_REPO} that describe the changed behavior, and open a docs pull request when a page is out of date or a new command, flag or field has no page.`;

const GH_PENDING_EXIT = 8;
const GH_FAILED_CHECK_EXIT = 1;
const GITHUB_RUN_URL_PATTERN =
  /^https:\/\/github\.com\/([\w.-]+)\/([\w.-]+)\/actions\/runs\/([1-9]\d*)(?:\/job\/[1-9]\d*)?$/u;
// gh prints "no required checks reported" for `--required` when no required
// check exists yet.
const NO_CHECKS_PATTERN = /no (?:required )?checks reported/iu;
const FAILED_BUCKETS = new Set(["fail", "cancel"]);
// gh run list matches --commit only against the full SHA. A short SHA gives
// an empty list and no error, so the wait would never see a run.
const FULL_SHA_PATTERN = /^[0-9a-f]{40}$/u;
// gh stops at this count, and update runs use a part of it. So the limit is the
// largest count that the GitHub API gives for one commit. gh reads the next
// page only when more runs exist.
const RUN_LIST_LIMIT = 1000;
// GitHub starts other `dynamic` runs for a push, for example the default setup
// of CodeQL. Those runs test the commit, so the event alone is not sufficient.
const UPDATE_RUN_EVENT = "dynamic";
const UPDATE_RUN_WORKFLOW = "Dependabot Updates";
// The CodeQL concurrency group of main lets a newer push replace a queued run,
// so a cancelled run is an analysis that moved to a newer commit.
const ANALYSIS_WORKFLOW = "CodeQL";
const UNFINISHED_BUCKETS = new Set(["pending", "cancel"]);
// gh pr view reports UNKNOWN until GitHub has computed the state, so only
// CONFLICTING stops the wait.
const CONFLICTING = "CONFLICTING";
// A push to main cancels the runs of the previous main commit through the
// concurrency group, so a cancelled run of a merge commit is usually no failure.
const CANCELLED_COMMIT_HINT =
  "A newer push to the branch can cancel the runs of this commit. Then wait for the newest commit that contains it, for example --commit $(git rev-parse origin/main).";
// The conclusions of a completed workflow run, as check buckets. Any other
// conclusion counts as a failure.
const RUN_BUCKETS = new Map([
  ["success", "pass"],
  ["neutral", "pass"],
  ["skipped", "skipping"],
  ["cancelled", "cancel"],
]);
// --follow reads the newest commit of its branch on this remote.
const FOLLOW_REMOTE = "origin";
// The branch of --follow-main, and the branch that the messages name when
// the script does not know the base branch.
const DEFAULT_BRANCH = "main";
const followRef = (branch) => `${FOLLOW_REMOTE}/${branch}`;
/**
 * True when `name` is a literal branch name for --follow. A leading dash
 * would read as a git option, and `@{...}` is a reference to another branch.
 * Git checks the other rules of a branch name.
 */
const isBranchName = (name) =>
  !name.startsWith("-") &&
  !name.includes("@{") &&
  spawnSync("git", ["check-ref-format", "--branch", name], { stdio: "ignore" }).status === 0;
// The maximum count of moves to a newer commit. Each move waits for a full
// CI run, so the --timeout budget usually stops the wait first.
const MAX_FOLLOW_HOPS = 10;
const GIT_NOT_ANCESTOR_EXIT = 1;
// A failed check of a pull request is compared with the newest completed run
// of the same check name on these newest commits of the base branch. The
// newest commit can still run, so older commits are a fallback.
const MAIN_COMMIT_LIMIT = 10;
const SHORT_SHA_LENGTH = 12;
const SECOND = 1000;
const MINUTE = 60 * SECOND;
// Path filters decide which workflows a push starts, so a commit or a pull
// request can get fewer checks than --min-checks. When the checks stay
// complete and unchanged this long, no further check comes, and the wait ends.
const SETTLE_MS = 10 * MINUTE;
// A pull request check set without a pass is not complete. The
// dependabot-auto-merge workflow skips at once on each pull request, so
// right after a push the only check can be a skip, before ci.yml registers
// its jobs.
const PASS_BUCKET = "pass";
// A pull-request workflow run that waits for maintainer approval.
const APPROVAL_BUCKET = "approval";
const APPROVAL_CONCLUSION = "action_required";
// GitHub creates all push runs of a commit together, and a new run is pending.
// So a complete set of runs contains all push runs. The short settle time catches a
// run that a completed run starts, for example through workflow_run.
export const COMMIT_SETTLE_MS = 2 * MINUTE;
// A GitHub API outage of a few minutes must not stop the wait. After a failed
// read, the delay doubles from the interval up to this cap. The wait stops
// when the reads fail for the whole error window.
const READ_RETRY_MAX_MS = 5 * MINUTE;
const READ_ERROR_WINDOW_SECONDS = 600;

const USAGE = `Usage: node scripts/ship-wait-checks.mjs (--pr <number> | --commit <sha>) [options]

Wait until a pull request has at least --min-checks checks and none of them
is pending. Then print a summary of the checks. With --commit, wait for the
workflow runs of a commit instead, for example a merge commit on main.

Pull request waits also discover unfinished workflows on the reported head,
including workflows queued before any jobs exist. With --required, a workflow
with registered checks is ignored when none of its checks is selected.

With --commit, the expected set is the set of runs that GitHub created for
the commit. Path filters decide which workflows a push starts, so the count
changes from commit to commit. The wait ends when all runs are complete and
no run started or changed for ${COMMIT_SETTLE_MS / MINUTE} minutes. A read without runs never ends
the wait.

GitHub attaches Dependabot update runs to the newest commit of the default
branch. With --commit, these runs do not count: the wait does not include
them, and they do not change the exit code. The script lists each update run
that has no pass, also a run that is still pending at the last read.

With --commit, a ${ANALYSIS_WORKFLOW} run that is pending or cancelled does not count
either, because its analysis takes an hour or more and is not a required
check. The script lists the run with its state. A completed ${ANALYSIS_WORKFLOW} run
counts, so a failed analysis still gives a failure. With --pr, the wait
includes each ${ANALYSIS_WORKFLOW} check.

When the change touches ${RELEASED_SKILLS_ROOT.join("/")}/, the script prints the companion
sync step: after a pass with --pr, and on any result with --commit. With
--commit, it names the sync pull request in ${SKILLS_COMPANION_REPO} whose pin
contains the commit. It gives the command of scripts/sync-skills-companion.mjs
only when no such pull request exists. When the change adds a changelog
fragment, it prints a reminder to check the public user documentation in
${PUBLIC_DOCS_REPO}. A failed read of
the changed files only prints a warning.

Options:
  --pr <number>           The pull request.
  --commit <sha>          The full 40-character commit SHA. Each workflow
                          run of the commit counts as one check, except a
                          Dependabot update run.
  --repo <owner/name>     The repository (default: the repository of the
                          working directory).
  --min-checks <count>    The count of checks that must exist. Use the
                          check count of a recent complete run. With --pr
                          and no --min-checks, the count is 1, and the
                          checks must stay complete and unchanged for
                          ${COMMIT_SETTLE_MS / MINUTE} minutes before the wait passes. With
                          --commit, the option is not necessary. When that
                          count of runs is complete, the wait ends before
                          the settle time.
  --required              Wait for the required checks only (--pr only).
                          When the repository reports no required checks,
                          wait for all checks.
  --head <sha>            Wait until the pull request head is this full
                          40-character SHA (--pr only). Right after a push,
                          GitHub can still report the checks of the old head.
                          Without --head, the script prints a warning.
  --follow <branch>       When the only failures are cancelled runs, wait
                          for the newest commit of ${FOLLOW_REMOTE}/<branch> instead,
                          if it contains the given commit (--commit only).
  --follow-main           The same as --follow ${DEFAULT_BRANCH}.
  --interval <seconds>    The time between two reads (default: 30).
  --timeout <minutes>     The maximum wait (default: 150). With
                          --follow, the maximum wait for all commits.
  --error-window <seconds>
                          The maximum time of failed reads in a row
                          (default: ${READ_ERROR_WINDOW_SECONDS}). After each failed read, the
                          delay to the next read doubles, from --interval
                          up to ${READ_RETRY_MAX_MS / MINUTE} minutes. A read that GitHub
                          refuses because of the API rate limit waits
                          until the limit resets, and does not count.
  -h, --help              Show this help.

With --pr, the wait stops when the pull request conflicts with its base
branch, because GitHub then starts no pull_request workflows.

With --pr, path filters can start fewer checks than --min-checks. When the
checks stay complete and unchanged for ${SETTLE_MS / MINUTE} minutes, the wait ends below the
count.

With --pr, the wait stops when a workflow run waits for maintainer approval,
which GitHub requires for some pull requests from a fork. No wait ends this
state: read the code of the pull request, approve the runs, and wait again.

With --pr, a set of checks without a passed check is not complete. Some
workflows skip at once on each pull request, before the CI workflow starts
its jobs. Such a set never passes. When it stays unchanged for ${SETTLE_MS / MINUTE} minutes,
the wait ends with exit code 0 and says that no check passed.

With --follow <branch>, the script runs "git fetch ${FOLLOW_REMOTE} <branch>" in the
working directory, so it does not work with --repo. The wait moves to a
newer commit at most ${MAX_FOLLOW_HOPS} times. It stops with exit code 0 when all
runs of a commit that contains the given commit pass or skip.

Exit codes: 0 when all checks pass or skip, 1 when a check fails or is
cancelled, or when --follow reaches the maximum count of moves, 2 for
invalid input, failed reads for the full --error-window, a timeout, a failed read
of ${FOLLOW_REMOTE}/<branch>, or a ${FOLLOW_REMOTE}/<branch> that does not contain the given commit,
3 when the pull request conflicts with its base branch, 4 when each failed
check also fails on the base branch, 5 when a workflow run waits for maintainer approval.

With --pr, the script reads the base branch of the pull request. It compares
each failed check with the newest completed run of the same check name on
the newest ${MAIN_COMMIT_LIMIT} commits of the base branch. A check that also fails on the base
branch gets the line "FAIL (also on <base> <sha>)". When all failed checks
fail on the base branch too, the exit code is 4: wait for the fix on the base
branch, merge the base branch into the branch, push, and wait again. A
cancelled check, or a failed check that the base branch does not have, keeps
exit code 1.

With --commit, the script compares each failed check in the same way with
the ${MAIN_COMMIT_LIMIT} commits before the given commit. With --follow, these are
still the commits before the given commit, not before the newer commit that
the wait moved to. A check that also failed before the commit gets the same
line, and when all failed checks failed before, the exit code is 4: the
failure does not come from the commit. The line names the branch of --follow,
or ${DEFAULT_BRANCH} without --follow. A cancelled or running run on an earlier commit does
not count, so the comparison moves to an older commit.`;

const formatSeconds = (ms) => {
  const seconds = Math.round(ms / SECOND);
  return `${seconds} ${seconds === 1 ? "second" : "seconds"}`;
};
const shortSha = (sha) => sha.slice(0, SHORT_SHA_LENGTH);
const commitLabel = (sha) => `Commit ${shortSha(sha)}`;

const bucketSummary = (checks) => {
  const counts = new Map();
  for (const { bucket } of checks) {
    counts.set(bucket, (counts.get(bucket) ?? 0) + 1);
  }
  return [...counts.entries()]
    .toSorted(([left], [right]) => left.localeCompare(right))
    .map(([bucket, count]) => `${bucket}=${count}`)
    .join(" ");
};

const checkSignature = (checks) =>
  checks
    .map(({ name, bucket }) => `${name}:${bucket}`)
    .toSorted()
    .join("\n");

const hasBucket = (checks, bucket) => checks.some((check) => check.bucket === bucket);
const hasFailure = (checks) => checks.some(({ bucket }) => FAILED_BUCKETS.has(bucket));

/** The status of a complete set that reached `minChecks`, or null. */
const countedStatus = (checks, unchangedMs, { requirePass, stableMs }) => {
  if (hasFailure(checks)) {
    return "fail";
  }
  const passed = !requirePass || hasBucket(checks, PASS_BUCKET);
  return passed && unchangedMs >= stableMs ? "pass" : null;
};

/**
 * The end status of one read of the checks, or null when the wait goes on.
 * `unchangedMs` is the time since the check set last changed.
 */
const completedStatus = (checks, unchangedMs, options) => {
  if (hasBucket(checks, APPROVAL_BUCKET)) {
    return hasFailure(checks) ? "fail" : "approval";
  }
  if (hasBucket(checks, "pending")) {
    return null;
  }
  const counted =
    checks.length >= options.minChecks ? countedStatus(checks, unchangedMs, options) : null;
  if (counted !== null) {
    return counted;
  }
  const settled = options.settleMs !== null && checks.length > 0 && unchangedMs >= options.settleMs;
  if (!settled) {
    return null;
  }
  return hasFailure(checks) ? "fail" : "settled";
};

/**
 * Plan the next read after a failed read. A rate-limited read (with
 * `retryAtMs`) waits for the reset and does not count as a failed read. Any
 * other failed read backs off and counts against the error window. Returns
 * `{ delayMs, readErrors, stop, counts }`, where `counts` tells whether the
 * delay counts against the error window.
 */
const failedRead = (
  read,
  { readErrors, errorMs, intervalMs, errorWindowMs, deadline, now, warn },
) => {
  if (read.retryAtMs !== undefined) {
    const delayMs = Math.max(read.retryAtMs - now(), intervalMs);
    warn(
      now() + delayMs <= deadline
        ? `Read of the checks failed: ${read.error}. Next read in ${formatSeconds(delayMs)}, after the rate limit resets.`
        : `Read of the checks failed: ${read.error}. The rate limit resets after the end of the wait.`,
    );
    return { delayMs, readErrors, stop: false, counts: false };
  }
  const errors = readErrors + 1;
  const windowLeftMs = errorWindowMs - errorMs;
  const delayMs = Math.min(intervalMs * 2 ** (errors - 1), READ_RETRY_MAX_MS, windowLeftMs);
  if (windowLeftMs <= 0 || now() + delayMs > deadline) {
    warn(`Read of the checks failed: ${read.error}`);
    return { delayMs, readErrors: errors, stop: true, counts: true };
  }
  warn(`Read of the checks failed: ${read.error}. Next read in ${formatSeconds(delayMs)}.`);
  return { delayMs, readErrors: errors, stop: false, counts: true };
};

/**
 * Read the checks until at least `minChecks` exist and none is pending.
 *
 * `readChecks()` returns `{ ok: true, checks }` or `{ ok: false, error }`. It
 * can also return `uncounted`, the runs that do not count. The result has the
 * `uncounted` runs of the last read.
 * `readMergeable()`, when given, returns `{ ok: true, mergeable }` or
 * `{ ok: false, error }`. It runs only while the checks are incomplete.
 * With `settleMs`, checks that stay complete and unchanged for that time end
 * the wait below `minChecks` with the status `settled`. Without it, too few
 * checks wait until the timeout.
 * With `requirePass`, a complete set without a `pass` check does not pass. It
 * can only end `settled` through `settleMs`. With `stableMs`, a complete set
 * passes only after it stays unchanged for that time. A failed check fails
 * the wait at once.
 * A check in the `approval` bucket ends the wait at once with the status
 * `approval`, because only a maintainer can start that run. A failed check
 * still wins.
 * Returns `{ status, checks, uncounted }` where `status` is `pass`, `settled`, `fail`,
 * `approval`, `conflict`, `timeout` or `error`. After a failed read of the checks, the
 * delay to the next read doubles from `intervalMs` up to `READ_RETRY_MAX_MS`.
 * The status is `error` (with `readErrors` and `errorMs`) when the planned
 * delays of the failed reads reach `errorWindowMs`, or when the deadline
 * comes during failed reads. A failed read of the mergeable state only warns.
 */
export const waitForChecks = async ({
  readChecks,
  readMergeable = null,
  settleMs = null,
  requirePass = false,
  stableMs = 0,
  minChecks,
  intervalMs,
  timeoutMs,
  errorWindowMs = READ_ERROR_WINDOW_SECONDS * SECOND,
  sleep = sleepMs,
  now = Date.now,
  warn = console.error,
}) => {
  const deadline = now() + timeoutMs;
  let checks = [];
  let uncounted = [];
  let readErrors = 0;
  // The sum of the planned delays since the first failed read. A wall-clock
  // difference would count the time of a machine in sleep mode as failed reads.
  let errorMs = 0;
  let signature = "";
  let changedAt = now();
  for (;;) {
    let delayMs = intervalMs;
    // The part of the delay that counts against the error window.
    let errorDelayMs = 0;
    const read = readChecks();
    if (read.ok) {
      readErrors = 0;
      errorMs = 0;
      checks = read.checks;
      uncounted = read.uncounted ?? [];
      const nextSignature = checkSignature(checks);
      if (nextSignature !== signature) {
        signature = nextSignature;
        changedAt = now();
      }
      const status = completedStatus(checks, now() - changedAt, {
        minChecks,
        requirePass,
        stableMs,
        settleMs,
      });
      if (status !== null) {
        return { status, checks, uncounted };
      }
    } else {
      const failed = failedRead(read, {
        readErrors,
        errorMs,
        intervalMs,
        errorWindowMs,
        deadline,
        now,
        warn,
      });
      if (failed.stop) {
        return { status: "error", checks, uncounted, readErrors: failed.readErrors, errorMs };
      }
      readErrors = failed.readErrors;
      delayMs = failed.delayMs;
      errorDelayMs = failed.counts ? delayMs : 0;
    }
    if (readMergeable !== null) {
      const state = readMergeable();
      if (!state.ok) {
        warn(`Read of the mergeable state failed: ${state.error}`);
      } else if (state.mergeable === CONFLICTING) {
        return { status: "conflict", checks, uncounted };
      }
    }
    if (now() + delayMs > deadline) {
      return { status: "timeout", checks, uncounted };
    }
    await sleep(delayMs);
    errorMs += errorDelayMs;
  }
};

/**
 * Wait for the workflow runs of a commit. The expected set is the set of runs
 * that GitHub created for the commit, so no count is necessary. The wait
 * passes when that set is complete and unchanged for `COMMIT_SETTLE_MS`.
 * A read without runs never passes. With `minChecks`, the wait also passes
 * as soon as that count of runs is complete. The other options and the
 * result are the same as for `waitForChecks`.
 */
export const waitForCommitRuns = ({ minChecks = null, ...options }) =>
  waitForChecks({
    ...options,
    minChecks: minChecks ?? Number.POSITIVE_INFINITY,
    settleMs: COMMIT_SETTLE_MS,
  });

/**
 * Wait for the checks of a pull request. A complete set needs at least one
 * `pass` check, because a set of skips only is not complete. Without
 * `minChecks`, the count is 1, and a complete set passes only after it stays
 * unchanged for `COMMIT_SETTLE_MS`. An explicit `minChecks` passes as soon as
 * that count is complete. The settle time is `SETTLE_MS` by default. The
 * other options and the result are the same as for `waitForChecks`.
 */
export const waitForPullRequestChecks = ({ minChecks = null, settleMs = SETTLE_MS, ...options }) =>
  waitForChecks({
    ...options,
    minChecks: minChecks ?? 1,
    settleMs,
    requirePass: true,
    stableMs: minChecks === null ? COMMIT_SETTLE_MS : 0,
  });

/** True when the checks contain a cancelled run and no real failure. */
const onlyCancelled = (checks) =>
  checks.some(({ bucket }) => bucket === "cancel") &&
  checks.every(({ bucket }) => bucket !== "fail");

/**
 * Wait for the runs of `commit`. While the only failures are cancelled runs,
 * read the newest commit of the base branch, and wait for that commit when it
 * contains `commit`.
 *
 * `waitCommit(sha, timeoutMs)` returns the result of `waitForChecks` for one
 * commit. `readHead()` returns `{ ok: true, sha }` or `{ ok: false, error }`.
 * `isAncestor(ancestor, descendant)` returns `{ ok: true, contains }` or
 * `{ ok: false, error }`. The timeout is one budget for all commits.
 * Returns the result of the last wait with the fields `commit` (the commit
 * of that wait), `origin` (the given commit) and `uncounted` (the runs of all
 * commits that do not count). The `status` can also be
 * `hops`, `diverged` (with `head`) or `head-error` (with `error`).
 */
export const followMain = async ({
  commit,
  waitCommit,
  readHead,
  isAncestor,
  timeoutMs,
  branch = DEFAULT_BRANCH,
  maxHops = MAX_FOLLOW_HOPS,
  now = Date.now,
  log = console.log,
}) => {
  const deadline = now() + timeoutMs;
  let current = commit;
  const uncounted = [];
  for (let hops = 0; ; hops += 1) {
    const result = await waitCommit(current, Math.max(deadline - now(), 0));
    uncounted.push(...(result.uncounted ?? []));
    const done = { ...result, uncounted, commit: current, origin: commit };
    if (result.status !== "fail" || !onlyCancelled(result.checks)) {
      return done;
    }
    if (hops >= maxHops) {
      return { ...done, status: "hops", maxHops };
    }
    const head = readHead();
    if (!head.ok) {
      return { ...done, status: "head-error", error: head.error };
    }
    if (head.sha === current) {
      log(
        `${commitLabel(current)} is the newest commit of ${followRef(branch)}, so no newer push cancelled its runs.`,
      );
      return done;
    }
    const contained = isAncestor(commit, head.sha);
    if (!contained.ok) {
      return { ...done, status: "head-error", error: contained.error };
    }
    if (!contained.contains) {
      return { ...done, status: "diverged", head: head.sha };
    }
    log(
      `${commitLabel(current)}: runs cancelled (${bucketSummary(result.checks)}). Wait for ${shortSha(head.sha)} of ${followRef(branch)} (move ${hops + 1} of ${maxHops}).`,
    );
    current = head.sha;
  }
};

/**
 * Turn the result of a `git rev-parse` run into `{ ok: true, sha }` or
 * `{ ok: false, error }`.
 */
export const parseGitHead = ({ error, status, stdout, stderr }) => {
  if (error) {
    return { ok: false, error: error.message };
  }
  const sha = stdout.trim();
  if (status !== 0 || !FULL_SHA_PATTERN.test(sha)) {
    return { ok: false, error: stderr.trim() || `git exited with ${status}` };
  }
  return { ok: true, sha };
};

/**
 * Turn the result of a `git merge-base --is-ancestor` run into
 * `{ ok: true, contains }` or `{ ok: false, error }`. Git exits with 0 when
 * the descendant contains the ancestor, and with 1 when it does not.
 */
export const parseGitAncestor = ({ error, status, stderr }) => {
  if (error) {
    return { ok: false, error: error.message };
  }
  if (status === 0 || status === GIT_NOT_ANCESTOR_EXIT) {
    return { ok: true, contains: status === 0 };
  }
  return { ok: false, error: stderr.trim() || `git exited with ${status}` };
};

const runGit = (args) => spawnSync("git", args, { encoding: "utf8" });

const REF_LOCK_ERROR = "cannot lock ref";

/**
 * Fetch the base branch, then read its newest commit. Another fetch in the
 * same clone can hold the ref lock, so a lock error gets one more fetch.
 */
export const gitHeadReader =
  (git, branch = DEFAULT_BRANCH) =>
  () => {
    // A bare name can also match a tag, and the fetch then leaves the
    // remote-tracking branch as it was. The refspec names the branch.
    const refspec = `+refs/heads/${branch}:refs/remotes/${followRef(branch)}`;
    const fetch = () => git(["fetch", "--quiet", FOLLOW_REMOTE, refspec]);
    let fetched = fetch();
    if (fetched.status !== 0 && fetched.stderr?.includes(REF_LOCK_ERROR)) {
      fetched = fetch();
    }
    if (fetched.error) {
      return { ok: false, error: fetched.error.message };
    }
    if (fetched.status !== 0) {
      return { ok: false, error: fetched.stderr.trim() || `git exited with ${fetched.status}` };
    }
    return parseGitHead(git(["rev-parse", "--verify", `refs/remotes/${followRef(branch)}`]));
  };

/** Check with git that `descendant` contains `ancestor`. */
const gitAncestorChecker = (git) => (ancestor, descendant) =>
  parseGitAncestor(git(["merge-base", "--is-ancestor", ancestor, descendant]));

/**
 * Turn the result of a `gh pr checks` run (`{ error, status, stdout,
 * stderr }`, as `spawnSync` returns it) into `{ ok: true, checks }` or
 * `{ ok: false, error }`.
 */
export const parseGhChecks = ({ error, status, stdout, stderr }) => {
  if (error) {
    return { ok: false, error: error.message };
  }
  // Pending and failed checks still have complete JSON for name selection.
  const failedChecks = status === GH_FAILED_CHECK_EXIT && stdout.trim() !== "";
  if (status === 0 || status === GH_PENDING_EXIT || failedChecks) {
    try {
      return { ok: true, checks: JSON.parse(stdout) };
    } catch (parseError) {
      return { ok: false, error: `gh printed invalid JSON: ${parseError.message}` };
    }
  }
  if (NO_CHECKS_PATTERN.test(stderr)) {
    return { ok: true, checks: [] };
  }
  return { ok: false, error: stderr.trim() || `gh exited with ${status}` };
};

const rollupCheck = (entry) => {
  if (
    entry?.__typename === "CheckRun" &&
    typeof entry.name === "string" &&
    typeof entry.status === "string"
  ) {
    return {
      name: entry.name,
      bucket:
        entry.status === "COMPLETED"
          ? (RUN_BUCKETS.get(entry.conclusion?.toLowerCase()) ?? "fail")
          : "pending",
      link: entry.detailsUrl,
    };
  }
  if (
    entry?.__typename === "StatusContext" &&
    typeof entry.context === "string" &&
    typeof entry.state === "string"
  ) {
    const pending = entry.state === "PENDING" || entry.state === "EXPECTED";
    return {
      name: entry.context,
      bucket: pending ? "pending" : entry.state === "SUCCESS" ? "pass" : "fail",
      link: entry.targetUrl,
    };
  }
  throw new Error("invalid statusCheckRollup entry");
};

const worstCheck = (checks) =>
  checks.find(({ bucket }) => bucket === "pending") ??
  checks.find(({ bucket }) => bucket === "fail") ??
  checks.find(({ bucket }) => bucket === "cancel") ??
  checks[0];

const supersededCancellations = (rollup, checks, readRun, names) => {
  const removed = new Set();
  // A replacement with a different job name cannot satisfy a required check.
  if (readRun === null || names !== null) {
    return { ok: true, removed };
  }
  const workflows = new Map();
  for (const [index, entry] of rollup.entries()) {
    if (
      entry.__typename !== "CheckRun" ||
      typeof entry.workflowName !== "string" ||
      entry.workflowName === ""
    ) {
      continue;
    }
    const group = workflows.get(entry.workflowName) ?? [];
    group.push(index);
    workflows.set(entry.workflowName, group);
  }
  for (const group of workflows.values()) {
    if (
      !group.some((index) => checks[index].bucket === "cancel") ||
      !group.some((index) => checks[index].bucket === "pass") ||
      new Set(group.map((index) => checks[index].name)).size < 2
    ) {
      continue;
    }
    const identities = new Map();
    for (const index of group) {
      const result = readRun(rollup[index].detailsUrl);
      if (!result.ok) {
        return result;
      }
      if (result.run === null) {
        continue;
      }
      const key = JSON.stringify([result.run.workflowId, result.run.head]);
      const runs = identities.get(key) ?? [];
      runs.push({ index, ...result.run });
      identities.set(key, runs);
    }
    for (const runs of identities.values()) {
      const newest = Math.max(...runs.map(({ createdAt }) => createdAt));
      const latest = runs.filter(({ createdAt }) => createdAt === newest);
      const runIds = new Set(latest.map(({ id }) => id));
      if (
        runIds.size !== 1 ||
        latest[0].id === undefined ||
        !latest.some(({ index }) => checks[index].bucket === "pass") ||
        latest.some(({ index }) => !["pass", "skipping"].includes(checks[index].bucket))
      ) {
        continue;
      }
      // Matrix expansion can rename every job. Only a completed successful
      // workflow proves replacement; a newer skipped label event does not.
      const replacement = readRun(rollup[latest[0].index].detailsUrl, { fresh: true });
      if (!replacement.ok) {
        return replacement;
      }
      if (
        replacement.run?.id !== latest[0].id ||
        replacement.run?.createdAt !== newest ||
        replacement.run?.workflowId !== latest[0].workflowId ||
        replacement.run?.head !== latest[0].head ||
        replacement.run?.status !== "completed" ||
        replacement.run?.conclusion !== "success"
      ) {
        continue;
      }
      for (const { index, createdAt } of runs) {
        if (createdAt < newest && checks[index].bucket === "cancel") {
          removed.add(index);
        }
      }
    }
  }
  return { ok: true, removed };
};

const currentRollupChecks = (rollup, readRun, names) => {
  const checks = rollup.map(rollupCheck);
  const superseded = supersededCancellations(rollup, checks, readRun, names);
  if (!superseded.ok) {
    return superseded;
  }
  const removed = superseded.removed;
  const groups = new Map();
  for (const [index, entry] of rollup.entries()) {
    if (
      removed.has(index) ||
      entry.__typename !== "CheckRun" ||
      typeof entry.workflowName !== "string" ||
      entry.workflowName === "" ||
      (names !== null && !names.has(entry.name))
    ) {
      continue;
    }
    const key = JSON.stringify([entry.workflowName, entry.name]);
    const group = groups.get(key) ?? [];
    group.push(index);
    groups.set(key, group);
  }
  for (const group of groups.values()) {
    if (group.length < 2) {
      continue;
    }
    const identities = new Map();
    const unknown = [];
    for (const index of group) {
      const result = readRun === null ? { ok: true, run: null } : readRun(rollup[index].detailsUrl);
      if (!result.ok) {
        return result;
      }
      if (result.run === null) {
        unknown.push(index);
        continue;
      }
      const key = JSON.stringify([result.run.workflowId, result.run.head]);
      const runs = identities.get(key) ?? [];
      runs.push({ index, ...result.run });
      identities.set(key, runs);
    }
    // Job start and completion order can differ from workflow creation order.
    // Display names alone cannot distinguish different workflows or commits.
    const representatives = [];
    for (const runs of identities.values()) {
      const newest = Math.max(...runs.map(({ createdAt }) => createdAt));
      const latest = runs.filter(({ createdAt }) => createdAt === newest);
      const active = latest.length === 1 ? latest : runs;
      const first = runs[0].index;
      checks[first] = worstCheck(active.map(({ index }) => checks[index]));
      representatives.push(first);
      for (const { index } of runs.slice(1)) {
        removed.add(index);
      }
    }
    // Unknown entries prove no additional identity, but must keep blocking.
    if (unknown.length > 0) {
      const first = representatives[0] ?? unknown[0];
      const candidates = unknown.map((index) => checks[index]);
      if (representatives.length > 0) {
        candidates.unshift(checks[first]);
      }
      checks[first] = worstCheck(candidates);
      for (const index of unknown) {
        if (index !== first) {
          removed.add(index);
        }
      }
    }
  }
  return {
    ok: true,
    checks: checks.filter(
      ({ name }, index) => !removed.has(index) && (names === null || names.has(name)),
    ),
  };
};

/**
 * Read the authoritative current-head checks returned by `gh pr view`.
 * Optional `readRun(url)` supplies workflow identity and creation metadata
 * for duplicate or canceled workflow checks; `{ fresh: true }` also requests
 * current run status. `names` limits checks to the required selection.
 */
const parseGhPrRollup = (
  { error, status, stdout, stderr },
  { readRun = null, names = null } = {},
) => {
  if (error) {
    return { ok: false, error: error.message };
  }
  if (status !== 0) {
    return { ok: false, error: stderr.trim() || `gh exited with ${status}` };
  }
  let rollup;
  try {
    rollup = JSON.parse(stdout)?.statusCheckRollup;
  } catch (parseError) {
    return { ok: false, error: `gh printed invalid JSON: ${parseError.message}` };
  }
  if (rollup === null) {
    return { ok: true, checks: [] };
  }
  if (!Array.isArray(rollup)) {
    return { ok: false, error: "gh printed invalid statusCheckRollup" };
  }
  try {
    return currentRollupChecks(rollup, readRun, names);
  } catch (parseError) {
    return { ok: false, error: `gh printed invalid check rollup: ${parseError.message}` };
  }
};

const ghRunMetadataReader = () => {
  const cached = new Map();
  return (detailsUrl, { fresh = false } = {}) => {
    const match = typeof detailsUrl === "string" ? GITHUB_RUN_URL_PATTERN.exec(detailsUrl) : null;
    if (match === null) {
      return { ok: true, run: null };
    }
    const [, owner, repo, id] = match;
    const endpoint = `repos/${owner}/${repo}/actions/runs/${id}`;
    if (!fresh && cached.has(endpoint)) {
      return { ok: true, run: cached.get(endpoint) };
    }
    const result = spawnSync("gh", ["api", endpoint, "--hostname", "github.com"], {
      encoding: "utf8",
    });
    if (result.error || result.status !== 0) {
      return {
        ok: false,
        error: result.error?.message ?? (result.stderr.trim() || `gh exited with ${result.status}`),
      };
    }
    let data;
    try {
      data = JSON.parse(result.stdout);
    } catch (parseError) {
      return { ok: false, error: `gh printed invalid workflow-run JSON: ${parseError.message}` };
    }
    const createdAt = typeof data?.created_at === "string" ? Date.parse(data.created_at) : NaN;
    if (
      !(createdAt > 0) ||
      data.html_url !== `https://github.com/${owner}/${repo}/actions/runs/${id}` ||
      !Number.isSafeInteger(data.workflow_id) ||
      data.workflow_id <= 0 ||
      typeof data.head_sha !== "string" ||
      !FULL_SHA_PATTERN.test(data.head_sha)
    ) {
      return { ok: false, error: "gh printed invalid workflow-run metadata" };
    }
    const run = { id: endpoint, createdAt, workflowId: data.workflow_id, head: data.head_sha };
    cached.set(endpoint, run);
    return {
      ok: true,
      run: fresh ? { ...run, status: data.status, conclusion: data.conclusion } : run,
    };
  };
};

/**
 * Turn the result of a `gh` run with JSON output into `{ ok: true, data }` with the parsed
 * JSON, or `{ ok: false, error }`.
 */
const parseGhApi = ({ error, status, stdout, stderr }) => {
  if (error) {
    return { ok: false, error: error.message };
  }
  if (status !== 0) {
    return { ok: false, error: stderr.trim() || `gh exited with ${status}` };
  }
  try {
    return { ok: true, data: JSON.parse(stdout) };
  } catch (parseError) {
    return { ok: false, error: `gh printed invalid JSON: ${parseError.message}` };
  }
};

const isUpdateRun = ({ event, workflowName }) =>
  event === UPDATE_RUN_EVENT && workflowName === UPDATE_RUN_WORKFLOW;

/** True for an analysis of main. The analysis of another branch or a pull request counts. */
const isMainAnalysis = ({ event, headBranch, workflowName }) =>
  workflowName === ANALYSIS_WORKFLOW && headBranch === "main" && event !== "pull_request";

/** The kind of a run that does not count for a commit, or null for a check. */
const uncountedKind = (run, bucket) => {
  if (isUpdateRun(run)) return "update";
  return isMainAnalysis(run) && UNFINISHED_BUCKETS.has(bucket) ? "analysis" : null;
};

/**
 * Turn the result of a `gh run list` run into `{ ok: true, checks, uncounted }`
 * or `{ ok: false, error }`. Each Dependabot update run and each unfinished
 * CodeQL run of main becomes one entry of `uncounted`, with its `kind`. Each other
 * workflow run becomes one check.
 */
export const parseGhRuns = (result) => {
  const read = parseGhApi(result);
  if (!read.ok) {
    return read;
  }
  const checks = [];
  const uncounted = [];
  for (const run of read.data) {
    const bucket =
      run.status === "completed" ? (RUN_BUCKETS.get(run.conclusion) ?? "fail") : "pending";
    const kind = uncountedKind(run, bucket);
    const name = kind === "update" ? run.displayTitle : run.workflowName;
    if (kind === null) checks.push({ name, bucket, link: run.url });
    else uncounted.push({ kind, name, bucket, link: run.url });
  }
  return { ok: true, checks, uncounted };
};

/**
 * Turn the result of a `gh pr view --json mergeable` run into
 * `{ ok: true, mergeable }` or `{ ok: false, error }`.
 */
export const parseGhMergeable = (result) => {
  const read = parseGhApi(result);
  return read.ok ? { ok: true, mergeable: read.data.mergeable } : read;
};

/** Read the mergeable state of `pr` with `gh pr view`. */
const ghMergeableReader =
  ({ pr, repo }) =>
  () => {
    const args = ["pr", "view", pr, "--json", "mergeable,mergeStateStatus"];
    if (repo !== null) {
      args.push("--repo", repo);
    }
    return parseGhMergeable(spawnSync("gh", args, { encoding: "utf8" }));
  };

/** Read the workflow runs of `commit` with `gh run list`. */
const ghRunsReader =
  ({ commit, repo }) =>
  () => {
    const args = [
      "run",
      "list",
      "--commit",
      commit,
      "--limit",
      String(RUN_LIST_LIMIT),
      "--json",
      "workflowName,displayTitle,event,headBranch,status,conclusion,url",
    ];
    if (repo !== null) {
      args.push("--repo", repo);
    }
    return parseGhRuns(spawnSync("gh", args, { encoding: "utf8" }));
  };

/** The `headRefOid` of `gh pr view` JSON, or null when it is unreadable. */
const reportedHead = (stdout) => {
  try {
    return JSON.parse(stdout)?.headRefOid ?? null;
  } catch {
    return null;
  }
};

/**
 * True when a successful `gh pr view` result names another head than `head`.
 * A failed or unreadable result is not stale: the rollup parser reports it.
 */
const isStaleHead = ({ status, stdout }, head) => {
  const reported = status === 0 ? reportedHead(stdout) : null;
  return typeof reported === "string" && reported !== head;
};

/** The pending check that keeps the wait going until GitHub shows the push. */
const HEAD_UPDATE_PENDING = {
  ok: true,
  checks: [{ name: "pull request head update", bucket: "pending" }],
};

/** Read PR workflows that can be queued before any check is registered. */
const readPrWorkflows = ({ head, repo }) => {
  const args = [
    "run",
    "list",
    "--commit",
    head,
    "--event",
    "pull_request",
    "--limit",
    String(RUN_LIST_LIMIT),
    "--json",
    "databaseId,workflowDatabaseId,workflowName,status,conclusion,url,headSha,event",
  ];
  if (repo !== null) args.push("--repo", repo);
  const read = parseGhApi(spawnSync("gh", args, { encoding: "utf8" }));
  if (!read.ok) return read;
  if (
    !Array.isArray(read.data) ||
    read.data.some(
      (run) =>
        !Number.isSafeInteger(run?.databaseId) ||
        run.databaseId <= 0 ||
        !Number.isSafeInteger(run.workflowDatabaseId) ||
        run.workflowDatabaseId <= 0 ||
        typeof run.workflowName !== "string" ||
        typeof run.status !== "string" ||
        typeof run.event !== "string" ||
        !FULL_SHA_PATTERN.test(run.headSha) ||
        typeof run.url !== "string" ||
        GITHUB_RUN_URL_PATTERN.exec(run.url)?.[3] !== String(run.databaseId),
    )
  )
    return { ok: false, error: "gh printed invalid pull-request workflow runs" };
  return {
    ok: true,
    runs: read.data.filter((run) => run.headSha === head && run.event === "pull_request"),
  };
};

/** Match required checks across attempts of the same workflow, using immutable IDs. */
const requiredWorkflowSelector = ({ checks, registered, readRun, head }) => {
  let selectedWorkflows = null;
  return (run) => {
    const belongs = (link) =>
      typeof link === "string" && (link === run.url || link.startsWith(`${run.url}/`));
    const known = registered.some((check) => belongs(check.detailsUrl ?? check.targetUrl));
    if (!known || checks.some((check) => belongs(check.link))) return { ok: true, required: true };
    if (selectedWorkflows === null) {
      selectedWorkflows = new Set();
      for (const check of checks) {
        const metadata = readRun(check.link);
        if (!metadata.ok) return metadata;
        if (metadata.run?.head === head) selectedWorkflows.add(metadata.run.workflowId);
      }
    }
    return { ok: true, required: selectedWorkflows.has(run.workflowDatabaseId) };
  };
};

/**
 * Keep unregistered jobs pending without adding completed passes to the check
 * count. A run that waits for approval registers no checks, so it counts in
 * every mode.
 */
const pendingWorkflowChecks = (runs, { names, ...context }) => {
  const selectRequired = requiredWorkflowSelector(context);
  const checks = [];
  for (const run of runs) {
    if (run.status === "completed" && run.conclusion === APPROVAL_CONCLUSION) {
      checks.push({
        name: `${run.workflowName} workflow (${run.databaseId})`,
        bucket: APPROVAL_BUCKET,
        link: run.url,
      });
      continue;
    }
    if (run.status === "completed") continue;
    if (names !== null) {
      const selected = selectRequired(run);
      if (!selected.ok) return selected;
      if (!selected.required) continue;
    }
    checks.push({
      name: `${run.workflowName} workflow (${run.databaseId})`,
      bucket: "pending",
      link: run.url,
    });
  }
  return { ok: true, checks };
};

/** Read current-head checks together with workflows that have not registered checks. */
const readHeadRollup = (args, { head, readRun, names, repo }) => {
  const view = spawnSync("gh", args, { encoding: "utf8" });
  if (head !== null && isStaleHead(view, head)) {
    return HEAD_UPDATE_PENDING;
  }
  const current = parseGhPrRollup(view, { readRun, names });
  if (!current.ok) return current;
  const actualHead = reportedHead(view.stdout);
  if (!FULL_SHA_PATTERN.test(actualHead)) {
    return { ok: false, error: "gh printed an invalid pull-request head" };
  }
  const workflows = readPrWorkflows({ head: actualHead, repo });
  if (!workflows.ok) return workflows;
  const pending = pendingWorkflowChecks(workflows.runs, {
    names,
    checks: current.checks,
    registered: JSON.parse(view.stdout).statusCheckRollup ?? [],
    readRun,
    head: actualHead,
  });
  return pending.ok ? { ok: true, checks: [...current.checks, ...pending.checks] } : pending;
};

/**
 * A repository without required checks makes `gh pr checks --required` report
 * none forever. Then wait for all checks, and say so once.
 */
const allChecksFallback = ({ pr, log }) => {
  let announced = false;
  return (read) => {
    const all = read();
    if (all.ok && all.checks.length > 0 && !announced) {
      announced = true;
      log(`PR ${pr} reports no required checks, so the wait covers all checks.`);
    }
    return all;
  };
};

/** Read current-head states; `gh pr checks --required` selects names only. */
const ghChecksReader = ({ pr, repo, required, head = null, log = console.log }) => {
  const readRun = ghRunMetadataReader();
  const fallback = allChecksFallback({ pr, log });
  return () => {
    const args = ["pr", "view", pr, "--json", "statusCheckRollup,headRefOid"];
    if (repo !== null) {
      args.push("--repo", repo);
    }
    let selected = null;
    if (required) {
      const selection = ["pr", "checks", pr, "--required", "--json", "name,bucket,link"];
      if (repo !== null) {
        selection.push("--repo", repo);
      }
      selected = parseGhChecks(spawnSync("gh", selection, { encoding: "utf8" }));
      if (!selected.ok) {
        return selected;
      }
      if (
        !Array.isArray(selected.checks) ||
        selected.checks.some((check) => typeof check?.name !== "string")
      ) {
        return { ok: false, error: "gh printed invalid required-check selection" };
      }
      if (selected.checks.length === 0) {
        return fallback(() => readHeadRollup(args, { head, readRun, names: null, repo }));
      }
    }
    const names = selected === null ? null : new Set(selected.checks.map(({ name }) => name));
    const current = readHeadRollup(args, { head, readRun, names, repo });
    if (!current.ok || selected === null) {
      return current;
    }
    const checks = current.checks;
    const present = new Set(checks.map(({ name }) => name));
    checks.push(
      ...selected.checks
        .filter(({ name }) => !present.has(name))
        .map((check) => ({ ...check, bucket: "pending" })),
    );
    return { ok: true, checks };
  };
};

const positiveInteger = (name, value) => {
  if (!/^[1-9]\d*$/u.test(value)) {
    throw new Error(`${name} must be a positive integer, not "${value}".`);
  }
  return Number(value);
};

/** Check `--head`: a full SHA, and only together with `--pr`. */
const validateHead = ({ head, pr }) => {
  if (head === undefined) {
    return;
  }
  if (pr === undefined) {
    throw new Error("--head works only with --pr.");
  }
  if (!FULL_SHA_PATTERN.test(head)) {
    throw new Error(`--head must be a full 40-character SHA, not "${head}".`);
  }
};

/**
 * The --min-checks count, or null when the option is absent. A pull request
 * wait then uses a count of 1 and a stable set (`waitForPullRequestChecks`).
 * A commit wait uses the runs that GitHub created as the expected set.
 */
const minChecksOption = (value) =>
  value === undefined ? null : positiveInteger("--min-checks", value);

/**
 * The branch of --follow or --follow-main, or null without them. Throws on
 * invalid input.
 */
const followOption = ({ follow, "follow-main": mainOnly, commit, repo }) => {
  if (follow !== undefined && mainOnly) {
    throw new Error("Give only one of --follow and --follow-main.");
  }
  const [option, branch] = mainOnly ? ["--follow-main", DEFAULT_BRANCH] : ["--follow", follow];
  if (branch === undefined) {
    return null;
  }
  if (!isBranchName(branch)) {
    throw new Error(`--follow must be a branch name, not "${branch}".`);
  }
  if (commit === undefined) {
    throw new Error(`${option} works only with --commit.`);
  }
  if (repo !== undefined) {
    throw new Error(
      `${option} reads ${followRef(branch)} of the working directory, so it does not work with --repo.`,
    );
  }
  return branch;
};

const parseOptions = (argv) => {
  const { values } = parseArgs({
    args: argv,
    options: {
      pr: { type: "string" },
      commit: { type: "string" },
      head: { type: "string" },
      repo: { type: "string" },
      "min-checks": { type: "string" },
      required: { type: "boolean", default: false },
      follow: { type: "string" },
      "follow-main": { type: "boolean", default: false },
      interval: { type: "string", default: "30" },
      timeout: { type: "string", default: "150" },
      "error-window": { type: "string", default: String(READ_ERROR_WINDOW_SECONDS) },
      help: { type: "boolean", short: "h", default: false },
    },
    strict: true,
  });
  if (values.help) {
    return { help: true };
  }
  if ((values.pr === undefined) === (values.commit === undefined)) {
    throw new Error("Give exactly one of --pr and --commit.");
  }
  const follow = followOption(values);
  if (values.commit !== undefined) {
    if (!FULL_SHA_PATTERN.test(values.commit)) {
      throw new Error(`--commit must be a full 40-character SHA, not "${values.commit}".`);
    }
    if (values.required) {
      throw new Error("--required works only with --pr.");
    }
  }
  validateHead(values);
  const pr = values.pr === undefined ? null : String(positiveInteger("--pr", values.pr));
  return {
    help: false,
    pr,
    commit: values.commit ?? null,
    label: pr === null ? commitLabel(values.commit) : `PR ${pr}`,
    repo: values.repo ?? null,
    // Absent stays undefined, and `ghChecksReader` defaults it to null.
    head: values.head,
    required: values.required,
    follow,
    minChecks: minChecksOption(values["min-checks"]),
    intervalMs: positiveInteger("--interval", values.interval) * SECOND,
    timeoutMs: positiveInteger("--timeout", values.timeout) * MINUTE,
    errorWindowMs: positiveInteger("--error-window", values["error-window"]) * SECOND,
  };
};

/** The SHAs of a `gh api .../commits` result, newest first. */
const parseGhCommits = (result) => {
  const read = parseGhApi(result);
  if (!read.ok) {
    return read;
  }
  const commits = read.data;
  if (!Array.isArray(commits) || commits.some((commit) => !FULL_SHA_PATTERN.test(commit?.sha))) {
    return { ok: false, error: "gh printed an invalid commit list" };
  }
  return { ok: true, shas: commits.map(({ sha }) => sha) };
};

/** The completed runs of `name` in a `gh api .../check-runs` result, as checks. */
const parseGhCheckRuns = (result, name) => {
  const read = parseGhApi(result);
  if (!read.ok) {
    return read;
  }
  const runs = read.data?.check_runs;
  if (!Array.isArray(runs)) {
    return { ok: false, error: "gh printed invalid check runs" };
  }
  const checks = runs
    .filter((run) => run?.name === name && run.status === "completed")
    .map(({ conclusion, html_url: link }) => ({
      name,
      bucket: RUN_BUCKETS.get(conclusion) ?? "fail",
      link,
    }));
  return { ok: true, checks };
};

const RATE_LIMIT_ERROR = /API rate limit (?:already )?exceeded/i;

/**
 * Wrap a checks reader. When GitHub refuses a read because of the API rate
 * limit, add `retryAtMs`, the time of the reset, so that the wait sleeps until
 * then and does not stop after its error window.
 */
export const withRateLimitWait = (readChecks, readReset) => () => {
  const read = readChecks();
  if (read.ok || !RATE_LIMIT_ERROR.test(read.error)) {
    return read;
  }
  const reset = readReset();
  return reset.ok ? { ...read, retryAtMs: reset.resetMs } : read;
};

/**
 * Make a reader of the reset time of one rate limit: `core` for REST reads,
 * `graphql` for `gh pr` reads. This read does not count against the limit.
 */
const ghRateLimitReset = (resource) => () => {
  const query = `.resources.${resource}.reset`;
  const result = spawnSync("gh", ["api", "rate_limit", "--jq", query], { encoding: "utf8" });
  const seconds = Number(result.stdout?.trim());
  if (result.status !== 0 || !Number.isInteger(seconds)) {
    return { ok: false, error: result.stderr?.trim() || "no reset time" };
  }
  return { ok: true, resetMs: seconds * SECOND };
};

const ghApi = (endpoint) => spawnSync("gh", ["api", endpoint], { encoding: "utf8" });

/**
 * The commits before `commit`, newest first, from a `gh api .../commits`
 * result that starts at `commit`.
 */
const parseEarlierCommits = (result, commit) => {
  const read = parseGhCommits(result);
  if (!read.ok) {
    return read;
  }
  if (read.shas[0] !== commit) {
    return { ok: false, error: `the history of ${shortSha(commit)} does not start at it` };
  }
  return { ok: true, shas: read.shas.slice(1) };
};

/** The completed workflow runs of `name` on `sha`, as checks. */
const completedRuns = (sha, name, readRuns) => {
  const read = readRuns(sha);
  if (!read.ok) {
    return read;
  }
  return {
    ok: true,
    checks: read.checks.filter((check) => check.name === name && check.bucket !== "pending"),
  };
};

/**
 * Turn the result of a `gh pr view --json baseRefName` run into
 * `{ ok: true, branch }` or `{ ok: false, error }`.
 */
const parseGhBaseBranch = (result) => {
  const read = parseGhApi(result);
  if (!read.ok) {
    return read;
  }
  const branch = read.data?.baseRefName;
  return typeof branch === "string" && branch !== ""
    ? { ok: true, branch }
    : { ok: false, error: "gh did not name the base branch of the pull request" };
};

/** Read the base branch of `pr` with `gh pr view`. */
const ghBaseBranchReader =
  ({ pr, repo }) =>
  () => {
    const args = ["pr", "view", pr, "--json", "baseRefName"];
    if (repo !== null) {
      args.push("--repo", repo);
    }
    return parseGhBaseBranch(spawnSync("gh", args, { encoding: "utf8" }));
  };

/**
 * The readers of the base branch for `compareWithMain`. With --pr, the
 * comparison reads the job check runs of the newest commits of the base
 * branch of the pull request. With --commit, it reads the workflow runs of
 * the commits before the given commit, because a commit wait reports
 * workflow runs. So a failure that the branch had before the merge does not
 * count against the merge. `readMainCommits` also returns the name of the
 * branch. Without --repo, gh fills in the `{owner}/{repo}` placeholder from
 * the repository of the working directory.
 */
export const ghMainReaders = (
  { repo = null, commit = null, pr = null, follow = null },
  api = ghApi,
  readRuns = (sha) => ghRunsReader({ commit: sha, repo })(),
  readBaseBranch = ghBaseBranchReader({ pr, repo }),
) => {
  const base = `repos/${repo ?? "{owner}/{repo}"}`;
  if (commit !== null) {
    return {
      readMainCommits: () => ({
        ...parseEarlierCommits(
          api(`${base}/commits?sha=${commit}&per_page=${MAIN_COMMIT_LIMIT + 1}`),
          commit,
        ),
        branch: follow ?? DEFAULT_BRANCH,
      }),
      readMainChecks: (sha, name) => completedRuns(sha, name, readRuns),
    };
  }
  return {
    readMainCommits: () => {
      const baseBranch = readBaseBranch();
      if (!baseBranch.ok) {
        return baseBranch;
      }
      const { branch } = baseBranch;
      const sha = encodeURIComponent(branch);
      return {
        ...parseGhCommits(api(`${base}/commits?sha=${sha}&per_page=${MAIN_COMMIT_LIMIT}`)),
        branch,
      };
    },
    readMainChecks: (sha, name) =>
      parseGhCheckRuns(
        api(
          `${base}/commits/${sha}/check-runs?check_name=${encodeURIComponent(name)}&filter=latest&per_page=100`,
        ),
        name,
      ),
  };
};

/**
 * The newest of `shas` with a completed run of `name`, when all its completed
 * runs of `name` fail, else null. A cancelled run does not count, because a
 * newer push to main cancels the runs of the older commits. Returns
 * `{ ok: true, sha }` or `{ ok: false, error }`.
 */
const mainFailure = (name, shas, readMainChecks) => {
  for (const sha of shas) {
    const read = readMainChecks(sha, name);
    if (!read.ok) {
      return read;
    }
    const finished = read.checks.filter(({ bucket }) => bucket !== "cancel");
    if (finished.length > 0) {
      return { ok: true, sha: finished.every(({ bucket }) => bucket === "fail") ? sha : null };
    }
  }
  return { ok: true, sha: null };
};

/**
 * Compare the failed checks of a failed pull request or commit wait with the
 * base branch.
 *
 * `readMainCommits()` returns `{ ok: true, shas, branch }`, newest first,
 * with the name of the base branch. `readMainChecks(sha, name)` returns the
 * completed runs of `name` on `sha` as `{ ok: true, checks }`. A check with
 * the bucket `fail` gets `main` (a SHA) when the same check fails on the
 * base branch. The result has the status `shared-with-main` when every
 * failed or cancelled check has `main`, and `base`, the branch name, when
 * the read named it. A failed read keeps the result and adds `mainError`.
 */
export const compareWithMain = (result, { readMainCommits, readMainChecks }) => {
  if (result.status !== "fail") {
    return result;
  }
  const commits = readMainCommits();
  const named =
    commits.branch === undefined
      ? { ...result, baseKnown: commits.ok }
      : { ...result, base: commits.branch };
  if (!commits.ok) {
    return { ...named, mainError: commits.error };
  }
  const checks = [];
  for (const check of result.checks) {
    const failure =
      check.bucket === "fail"
        ? mainFailure(check.name, commits.shas, readMainChecks)
        : { ok: true, sha: null };
    if (!failure.ok) {
      return { ...named, mainError: failure.error };
    }
    checks.push(failure.sha === null ? check : { ...check, main: failure.sha });
  }
  const shared = checks
    .filter(({ bucket }) => FAILED_BUCKETS.has(bucket))
    .every(({ main }) => main !== undefined);
  return { ...named, checks, status: shared ? "shared-with-main" : "fail" };
};

/**
 * The warning for a failed read of the base branch checks. `baseKnown` is
 * false when the read of the base branch name failed, so no name exists.
 */
const baseReadWarning = ({ base, baseKnown }, error) =>
  baseKnown
    ? `Read of the ${base} checks failed, so no check counts as shared with ${base}: ${error}`
    : `Read of the base branch checks failed, so no check counts as shared with the base branch: ${error}`;

/** The headline for runs that wait for maintainer approval. */
const approvalHeadline = (label, checks, summary) => {
  const count = checks.filter(({ bucket }) => bucket === APPROVAL_BUCKET).length;
  const runs = count === 1 ? "1 workflow run waits" : `${count} workflow runs wait`;
  return `${label}: ${runs} for maintainer approval, so GitHub does not start the jobs (${summary}). Read the code of the pull request, approve each run with gh api -X POST repos/<owner>/<repo>/actions/runs/<run id>/approve, and wait again.`;
};

const HEAD_WARNING =
  "Warning: --pr without --head. Right after a push, GitHub can still report the checks of the old head. Give --head <full sha> of the pushed tip.";

const EXIT_CODES = {
  pass: 0,
  settled: 0,
  fail: 1,
  hops: 1,
  timeout: 2,
  error: 2,
  "head-error": 2,
  diverged: 2,
  conflict: 3,
  "shared-with-main": 4,
  approval: 5,
};

const UNCOUNTED_GROUPS = [
  {
    kind: "update",
    label: "UPDATE",
    title: (summary) =>
      `Dependabot update runs without a pass (${summary}). They do not test the commit, so they do not change the result:`,
  },
  {
    kind: "analysis",
    label: "ANALYSIS",
    title: (summary) =>
      `${ANALYSIS_WORKFLOW} runs without a result (${summary}). They are not required checks, so the wait does not include them:`,
  },
];

/**
 * Print the runs that do not count and have no pass. A pending run is in the
 * list too, because the wait can end before that run fails.
 */
const reportUncounted = (uncounted, log) => {
  const open = uncounted.filter(({ bucket }) => bucket !== PASS_BUCKET && bucket !== "skipping");
  for (const { kind, label, title } of UNCOUNTED_GROUPS) {
    const runs = open.filter((run) => run.kind === kind);
    if (runs.length > 0) {
      log(title(bucketSummary(runs)));
    }
    for (const { bucket, name, link } of runs) {
      log(`  ${label} ${bucket.toUpperCase()}: ${name} ${link ?? ""}`.trimEnd());
    }
  }
};

/**
 * Print the result of `waitForChecks` or `followMain` and return the exit
 * code.
 */
export const reportChecks = (
  {
    status,
    checks,
    uncounted = [],
    origin = "",
    head = "",
    error = "",
    maxHops = MAX_FOLLOW_HOPS,
    readErrors = 0,
    errorMs = 0,
    mainError = null,
    base = DEFAULT_BRANCH,
    baseKnown = true,
  },
  { label, minChecks, settleMs = SETTLE_MS, commit = null, follow = null },
  log = console.log,
  warn = console.error,
) => {
  const summary = checks.length === 0 ? "no checks" : bucketSummary(checks);
  const settleMinutes = settleMs / MINUTE;
  const headline = {
    pass: `${label}: all checks passed (${summary}).`,
    settled:
      commit === null && !checks.some(({ bucket }) => bucket === PASS_BUCKET)
        ? `${label}: no check passed, and no check started or changed for ${settleMinutes} minutes (${summary}). The CI workflow can still be missing.`
        : minChecks === null
          ? `${label}: all ${checks.length} runs passed, and no run started or changed for ${settleMinutes} minutes (${summary}).`
          : `${label}: all ${checks.length} checks passed, fewer than --min-checks ${minChecks}, and no check started or changed for ${settleMinutes} minutes (${summary}).`,
    fail: `${label}: checks failed (${summary}).`,
    "shared-with-main":
      commit === null
        ? `${label}: checks failed, and each failed check also fails on ${base} (${summary}). Wait for the fix on ${base}, merge ${base} into the branch, push, and wait again.`
        : `${label}: checks failed, and each failed check also failed on an earlier commit of ${base} (${summary}). The failure does not come from this commit.`,
    timeout:
      minChecks === null
        ? `${label}: timed out with ${checks.length} checks (${summary}).`
        : `${label}: timed out with ${checks.length} of at least ${minChecks} checks (${summary}).`,
    error: `${label}: stopped after ${readErrors} failed reads of the checks in ${formatSeconds(errorMs)}.`,
    hops: `${label}: runs cancelled again after ${maxHops} moves to a newer commit (${summary}).`,
    // Only a wait with --follow ends with `head-error` or `diverged`.
    "head-error": `${label}: read of ${followRef(follow)} failed: ${error}`,
    diverged: `${label}: ${followRef(follow)} at ${shortSha(head)} does not contain commit ${shortSha(origin)}, so the wait stops.`,
    conflict: `${label}: the pull request conflicts with its base branch, so GitHub starts no pull_request workflows (${summary}). Update the branch, push, and wait again.`,
    approval: approvalHeadline(label, checks, summary),
  }[status];
  log(headline);
  for (const check of checks.filter(
    ({ bucket }) => FAILED_BUCKETS.has(bucket) || bucket === APPROVAL_BUCKET,
  )) {
    const also = check.main === undefined ? "" : ` (also on ${base} ${shortSha(check.main)})`;
    log(`  ${check.bucket.toUpperCase()}${also}: ${check.name} ${check.link ?? ""}`.trimEnd());
  }
  reportUncounted(uncounted, log);
  if (mainError !== null) {
    warn(baseReadWarning({ base, baseKnown }, mainError));
  }
  if (follow === null && commit !== null && checks.some(({ bucket }) => bucket === "cancel")) {
    log(CANCELLED_COMMIT_HINT);
  }
  return EXIT_CODES[status];
};

const SKILLS_PATH_PREFIX = `${RELEASED_SKILLS_ROOT.join("/")}/`;

/**
 * True when a changed path is a changelog fragment. A fragment marks a change
 * that users see, so the public user documentation can need an update too.
 */
export const isChangelogFragment = (path) =>
  path.startsWith(CHANGELOG_FRAGMENT_DIR) &&
  path.endsWith(".md") &&
  path !== `${CHANGELOG_FRAGMENT_DIR}README.md`;
const SKILLS_SYNC_COMMAND = "node scripts/sync-skills-companion.mjs --pin";
const SKILLS_PUBLISH_STEP = "and publish its commit with the commands that it prints.";
const SKILLS_CONTRACT_NOTE =
  'The "Public skills contract" job only warns in CI, so a green run does not prove the sync. The same job in Release Validation fails until the sync lands.';
const CHANGED_PATHS = ".filename, .previous_filename // empty";

/**
 * Read changed paths from a paginated REST endpoint. `gh pr view --json files`
 * stops at 100 files. A rename counts for its old path too, because the old
 * file stays in the companion until the sync.
 */
const ghChangedPathsReader = (repo, resource, items) => () => {
  const { error, status, stdout, stderr } = spawnSync(
    "gh",
    [
      "api",
      `repos/${repo ?? "{owner}/{repo}"}/${resource}`,
      "--paginate",
      "--jq",
      `${items} | ${CHANGED_PATHS}`,
    ],
    { encoding: "utf8" },
  );
  if (error) {
    return { ok: false, error: error.message };
  }
  if (status !== 0) {
    return { ok: false, error: stderr.trim() || `gh exited with ${status}` };
  }
  return { ok: true, paths: stdout.split("\n").filter(Boolean) };
};

/**
 * Print the companion sync step when the change touches the released skills.
 * A failed read only warns, so it never changes the exit code of the wait.
 */
const reportSkillsSync = (
  read,
  { label, step, onDefaultBranch = true },
  log = console.log,
  warn = console.error,
) => {
  if (!read.ok) {
    warn(`${label}: read of the changed files failed: ${read.error}`);
    warn(`When the change touches ${SKILLS_PATH_PREFIX}: ${step}`);
    warn(`When the change adds a changelog fragment: ${PUBLIC_DOCS_STEP}`);
    return;
  }
  if (read.paths.some((path) => path.startsWith(SKILLS_PATH_PREFIX))) {
    log(`${label}: the change touches ${SKILLS_PATH_PREFIX}. ${step}`);
    if (onDefaultBranch) {
      log(SKILLS_CONTRACT_NOTE);
    }
  }
  if (read.paths.some(isChangelogFragment)) {
    log(`${label}: the change adds a changelog fragment. ${PUBLIC_DOCS_STEP}`);
  }
};

/**
 * The companion sync step for a change on `branch`. The sync workflow and
 * the hand run accept only a commit of the default branch, so a change on
 * another branch waits for its merge into the default branch.
 */
export const skillsSyncStepOn = (branch, step) =>
  branch === DEFAULT_BRANCH
    ? step
    : `The Skills companion sync runs only for ${DEFAULT_BRANCH}. Do no sync for ${branch}. The sync follows when ${branch} merges into ${DEFAULT_BRANCH}.`;

const reportPrSkillsSync = ({ pr, repo, label }) => {
  const base = ghBaseBranchReader({ pr, repo })();
  const branch = base.ok ? base.branch : DEFAULT_BRANCH;
  reportSkillsSync(ghChangedPathsReader(repo, `pulls/${pr}/files`, ".[]")(), {
    label,
    step: skillsSyncStepOn(
      branch,
      `After the merge, the Skills companion sync workflow opens a ${SKILLS_SYNC_BRANCH} pull request in ${SKILLS_COMPANION_REPO}. Merge that pull request. Only when none opens, run ${SKILLS_SYNC_COMMAND} <merge commit> ${SKILLS_PUBLISH_STEP}`,
    ),
    onDefaultBranch: branch === DEFAULT_BRANCH,
  });
};

const SYNC_PIN = /fallow-rs\/fallow@([0-9a-f]{7,40})/u;
// A hand run of scripts/sync-skills-companion.mjs prints this branch prefix.
const HAND_SYNC_BRANCH_PREFIX = "docs/sync-fallow-";

/**
 * Whether `pin` contains `commit`: `true`, `false`, or `null` when the local
 * clone cannot answer (for example an unknown object before a fetch).
 */
const gitPinContains = (commit, pin) => {
  const { status } = spawnSync("git", ["merge-base", "--is-ancestor", commit, pin], {
    stdio: "ignore",
  });
  if (status === 0) {
    return true;
  }
  return status === 1 ? false : null;
};

const isSyncPull = (pull) =>
  pull.headRefName === SKILLS_SYNC_BRANCH ||
  (pull.headRefName ?? "").startsWith(HAND_SYNC_BRANCH_PREFIX);

/**
 * The companion sync step for a merged commit, from the sync pull requests of
 * the companion (`gh pr list --json url,state,body,headRefName`): the pull
 * requests of the sync workflow and of a hand run. The workflow force-pushes
 * one branch, so an open pull request can hold a later pin. A pin contains the
 * commit when it is the commit or a later commit of `main`. A run of the sync
 * script by hand next to such a pull request makes a second pull request with
 * the same content.
 */
export const commitSkillsSyncStep = (read, commit, pinContains = gitPinContains) => {
  const handRun = `run ${SKILLS_SYNC_COMMAND} ${commit} ${SKILLS_PUBLISH_STEP}`;
  if (!read.ok || !Array.isArray(read.data)) {
    const reason = read.ok ? "gh printed no list" : read.error;
    return `The read of the sync pull requests failed (${reason}). Check ${SKILLS_COMPANION_REPO} for an open ${SKILLS_SYNC_BRANCH} pull request and merge it. Only when there is none, ${handRun}`;
  }
  const pulls = read.data.filter(isSyncPull).map((pull) => ({
    ...pull,
    pin: SYNC_PIN.exec(pull.body ?? "")?.[1],
  }));
  const contains = (pull) =>
    pull.pin !== undefined &&
    (commit.startsWith(pull.pin) || pinContains(commit, pull.pin) === true);
  const merged = pulls.find((pull) => pull.state === "MERGED" && contains(pull));
  if (merged !== undefined) {
    return `${merged.url} already synced ${SKILLS_COMPANION_REPO} to this commit or a later one.`;
  }
  const open = pulls.find((pull) => pull.state === "OPEN" && contains(pull));
  if (open !== undefined) {
    return `Merge ${open.url}, the open sync pull request. Do not run the sync script by hand.`;
  }
  const older = pulls.find((pull) => pull.state === "OPEN");
  if (older !== undefined) {
    return `The open sync pull request ${older.url} holds pin ${older.pin ?? "unknown"}, which does not contain this commit. Start the Skills companion sync workflow again on main with workflow_dispatch. Only when it opens no pull request, ${handRun}`;
  }
  return `No sync pull request names this commit. When the Skills companion sync workflow opens none, ${handRun}`;
};

const readSkillsSyncPulls = () =>
  parseGhApi(
    spawnSync(
      "gh",
      [
        "pr",
        "list",
        "--repo",
        SKILLS_COMPANION_REPO,
        "--state",
        "all",
        "--limit",
        "30",
        "--json",
        "number,url,state,body,headRefName",
      ],
      { encoding: "utf8" },
    ),
  );

/**
 * The note for a pull request whose wait ended without a failure but that
 * still needs an approving review, or null. Armed auto-merge waits on that
 * review without a message. A maintainer commit under a CODEOWNERS path of a
 * contributor pull request is a common cause. GitHub refuses an approval
 * from the author of the pull request.
 */
export const reviewRequiredNote = (decision, { pr, repo }) => {
  if (decision !== "REVIEW_REQUIRED") {
    return null;
  }
  const repoFlag = repo === null ? "" : ` --repo ${repo}`;
  return `Pull request ${pr}: the pull request also needs an approving review before the merge. Review the changes under the CODEOWNERS paths. When that review is done, a person who is not the author approves: \`gh pr review ${pr} --approve${repoFlag}\`.`;
};

const reportReviewRequired = ({ pr, repo }) => {
  const args = ["pr", "view", pr, "--json", "reviewDecision"];
  if (repo !== null) {
    args.push("--repo", repo);
  }
  const read = parseGhApi(spawnSync("gh", args, { encoding: "utf8" }));
  if (!read.ok) {
    console.error(`Read of the review decision failed: ${read.error}`);
    return;
  }
  const note = reviewRequiredNote(read.data.reviewDecision, { pr, repo });
  if (note !== null) {
    console.log(note);
  }
};

// The merged commit needs the step on any result: the missing sync is itself
// a reason for a failed contract job on main.
const reportCommitSkillsSync = ({ commit, repo, follow }) => {
  const read = ghChangedPathsReader(repo, `commits/${commit}`, ".files[]")();
  const branch = follow ?? DEFAULT_BRANCH;
  const onDefaultBranch = branch === DEFAULT_BRANCH;
  const touchesSkills = !read.ok || read.paths.some((path) => path.startsWith(SKILLS_PATH_PREFIX));
  const step =
    touchesSkills && onDefaultBranch ? commitSkillsSyncStep(readSkillsSyncPulls(), commit) : "";
  reportSkillsSync(read, {
    label: commitLabel(commit),
    step: skillsSyncStepOn(branch, step),
    onDefaultBranch,
  });
};

const main = async () => {
  let options;
  try {
    options = parseOptions(process.argv.slice(2));
  } catch (error) {
    console.error(`${error.message}\n\n${USAGE}`);
    return 2;
  }
  if (options.help) {
    console.log(USAGE);
    return 0;
  }
  if (options.follow !== null) {
    const result = await followMain({
      commit: options.commit,
      branch: options.follow,
      timeoutMs: options.timeoutMs,
      waitCommit: (sha, timeoutMs) =>
        waitForCommitRuns({
          ...options,
          timeoutMs,
          readChecks: withRateLimitWait(
            ghRunsReader({ commit: sha, repo: options.repo }),
            ghRateLimitReset("core"),
          ),
        }),
      readHead: gitHeadReader(runGit, options.follow),
      isAncestor: gitAncestorChecker(runGit),
    });
    const code = reportChecks(compareWithMain(result, ghMainReaders(options)), {
      ...options,
      label: commitLabel(result.commit),
      settleMs: COMMIT_SETTLE_MS,
    });
    reportCommitSkillsSync(options);
    return code;
  }
  if (options.commit !== null) {
    const result = await waitForCommitRuns({
      ...options,
      readChecks: withRateLimitWait(ghRunsReader(options), ghRateLimitReset("core")),
    });
    const code = reportChecks(compareWithMain(result, ghMainReaders(options)), {
      ...options,
      settleMs: COMMIT_SETTLE_MS,
    });
    reportCommitSkillsSync(options);
    return code;
  }
  if (options.head === undefined) {
    console.error(HEAD_WARNING);
  }
  const result = await waitForPullRequestChecks({
    ...options,
    readChecks: withRateLimitWait(ghChecksReader(options), ghRateLimitReset("graphql")),
    readMergeable: ghMergeableReader(options),
  });
  const code = reportChecks(compareWithMain(result, ghMainReaders(options)), options);
  if (code === 0) {
    reportPrSkillsSync(options);
    reportReviewRequired(options);
  }
  return code;
};

if (process.argv[1] !== undefined && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  process.exitCode = await main();
}
