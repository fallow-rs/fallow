#!/usr/bin/env node
// Compares the JSON reports of repeated `fallow mutation` runs on one project
// and scope. The result is the flaky rate: the part of the executed mutants
// that did not get the same status in each run. See docs/mutation-testing.md.

import { readFileSync } from "node:fs";
import { isDirectInvocation } from "./lib/cli-entry.mjs";

const EXECUTED = new Set(["killed", "timeout", "survived", "flaky", "runtime_error"]);
const DETECTED = new Set(["killed", "timeout"]);
const MIN_RUNS = 2;
/** The operator whose mutants stay outside the mutation score. */
const UNSCORED_OPERATOR = "reverted-change";

/**
 * The status of each mutant that ran in one report. A result from the result
 * cache did not run, so it says nothing about the stability of this run.
 */
const executedStatuses = (report) =>
  new Map(
    (report.mutants ?? [])
      .filter((mutant) => EXECUTED.has(mutant.status) && mutant.cached !== true)
      .map((mutant) => [mutant.mutant_id, mutant.status]),
  );

/** The count of results from the result cache in one report. */
const cachedCount = (report) =>
  (report.mutants ?? []).filter((mutant) => mutant.cached === true).length;

/** The ids that each run executed, sorted. */
const comparedIds = (runs) => {
  const [first, ...rest] = runs;
  return [...first.keys()].filter((id) => rest.every((run) => run.has(id))).toSorted();
};

const isStable = (distinct) => distinct.size === 1 && !distinct.has("flaky");

/**
 * The entry of one compared mutant, or null when it is stable.
 * @param {string} id
 * @param {string[]} statuses
 * @param {boolean} scored false for a mutant outside the score, which never
 *   flips the score
 */
const unstableEntry = (id, statuses, scored) => {
  const distinct = new Set(statuses);
  if (isStable(distinct)) return null;
  const scoreFlip =
    scored && statuses.some((status) => DETECTED.has(status)) && distinct.has("survived");
  return {
    mutant_id: id,
    statuses,
    score_flip: scoreFlip,
    timeout_flip: scoreFlip && distinct.has("timeout"),
    runtime_error_flip: distinct.has("runtime_error"),
  };
};

/**
 * Compares the reports of repeated runs.
 *
 * A mutant is compared when each run executed it. A compared mutant is
 * unstable when its status is not the same in each run, or when one run gave
 * it `flaky`. A score flip is an unstable mutant that one run detected
 * (`killed` or `timeout`) and another run gave `survived`. A timeout flip is a
 * score flip with `timeout` in one run: a retry of timed-out mutants removes
 * only this kind of flip. A runtime-error flip is an unstable mutant with
 * `runtime_error` in one run: the companion failed, not the tests.
 * @param {Array<{ mutants?: Array<{ mutant_id: string, status: string }> }>} reports
 */
export const compareRuns = (reports) => {
  if (reports.length < MIN_RUNS) {
    throw new Error(`compare at least ${MIN_RUNS} reports, got ${reports.length}`);
  }
  const runs = reports.map(executedStatuses);
  const compared = comparedIds(runs);
  const unscored = new Set(
    reports.flatMap((report) =>
      (report.mutants ?? [])
        .filter((mutant) => mutant.operator === UNSCORED_OPERATOR)
        .map((mutant) => mutant.mutant_id),
    ),
  );
  const unstable = compared
    .map((id) =>
      unstableEntry(
        id,
        runs.map((run) => run.get(id)),
        !unscored.has(id),
      ),
    )
    .filter((entry) => entry !== null);
  const count = (key) => unstable.filter((entry) => entry[key]).length;
  const rate = (value) => (compared.length === 0 ? null : value / compared.length);
  const scoreFlips = count("score_flip");
  const timeoutFlips = count("timeout_flip");
  const runtimeErrorFlips = count("runtime_error_flip");
  return {
    runs: reports.length,
    counts: reports.map((report) => report.summary?.counts ?? null),
    cached: reports.map(cachedCount),
    compared: compared.length,
    unstable: unstable.length,
    unstable_rate: rate(unstable.length),
    score_flips: scoreFlips,
    score_flip_rate: rate(scoreFlips),
    timeout_flips: timeoutFlips,
    timeout_flip_rate: rate(timeoutFlips),
    runtime_error_flips: runtimeErrorFlips,
    runtime_error_flip_rate: rate(runtimeErrorFlips),
    mutants: unstable,
  };
};

const main = (paths) => {
  const reports = paths.map((path) => JSON.parse(readFileSync(path, "utf8")));
  process.stdout.write(`${JSON.stringify(compareRuns(reports), null, 2)}\n`);
};

if (isDirectInvocation(import.meta.url)) {
  main(process.argv.slice(2));
}
