import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { test } from "node:test";

const BUILD = "build --locked --workspace --bin fallow-connect --bin fallow-coverage";
// `--tests` selects the features of a workspace test run, so the test step of the
// job reuses this build. The coverage jobs run their tests in another target
// directory and cannot reuse it.
const TESTS_BUILD = BUILD.replace("--workspace", "--workspace --tests");
const buildArgs = (id) => (id === "ci.yml/check" ? TESTS_BUILD : BUILD);
// The step has no other key, so an `if` or a comment does not pass the check.
const buildStep = (command) =>
  `\n      - name: Build extensions for the MCP tests\n        run: ${command}\n\n`;
// A job on a pinned toolchain must build the extensions with that toolchain.
const NIGHTLY_CARGO = 'cargo +"$NIGHTLY_TOOLCHAIN"';
// The `surface_differential` tests do not use the extensions.
const MCP_TESTS =
  /^(?!\s*#).*cargo (?:\+\S+ )?(?:test|nextest run|llvm-cov(?! clean))\b(?=[^\n]* (?:--workspace\b|-p fallow-mcp [^\n]*--test integration\b(?! surface_differential)))/mu;

/** The `[name, text]` pairs of the jobs in one workflow file. */
const workflowJobs = (source) => {
  const [, jobs = ""] = source.split(/^jobs:$/mu);
  return jobs
    .split(/^(?= {2}[\w-]+:$)/mu)
    .map((text) => [text.match(/^ {2}([\w-]+):$/mu)?.[1], text])
    .filter(([name]) => name);
};

const mcpTestJobs = readdirSync(".github/workflows")
  .filter((file) => /\.ya?ml$/u.test(file))
  .flatMap((file) =>
    workflowJobs(readFileSync(`.github/workflows/${file}`, "utf8")).map(([name, text]) => ({
      id: `${file}/${name}`,
      text,
      testsAt: text.search(MCP_TESTS),
    })),
  )
  .filter(({ testsAt }) => testsAt !== -1);

test("the policy finds each job that runs the MCP tests", () => {
  const ids = mcpTestJobs.map(({ id }) => id);
  for (const id of [
    "ci.yml/check",
    "coverage.yml/coverage",
    "branch-coverage.yml/branch-coverage",
    "release-validation.yml/windows-verify",
    "release-validation.yml/arm64-verify",
  ]) {
    assert.ok(ids.includes(id), `${id} must run the MCP tests`);
  }
});

// The MCP tests fail when the two extension executables are missing, and a
// workspace test run does not build them.
test("each job builds the MCP extensions before the MCP tests", () => {
  for (const { id, text, testsAt } of mcpTestJobs) {
    const cargo = text.slice(testsAt).split("\n", 1)[0].includes(NIGHTLY_CARGO)
      ? NIGHTLY_CARGO
      : "cargo";
    const command = `${cargo} ${buildArgs(id)}`;
    const buildAt = text.indexOf(buildStep(command));
    assert.ok(
      buildAt !== -1 && buildAt < testsAt,
      `${id} must run \`${command}\` before its tests`,
    );
  }
});

// cargo-llvm-cov has its own target directory, and the tests look for the
// executables next to their own binary.
test("each coverage job copies the MCP extensions after the clean step", () => {
  const jobs = mcpTestJobs.filter(({ text }) => text.includes("llvm-cov --no-clean"));
  assert.deepEqual(jobs.map(({ id }) => id).toSorted(), [
    "branch-coverage.yml/branch-coverage",
    "coverage.yml/coverage",
  ]);
  for (const { id, text } of jobs) {
    assert.match(
      text,
      /cargo (?:\+\S+ )?llvm-cov clean --workspace\n[^]*cp target\/debug\/fallow-connect target\/debug\/fallow-coverage target\/llvm-cov-target\/debug\/\n\s+cargo (?:\+\S+ )?llvm-cov --no-clean --workspace/u,
      id,
    );
  }
});
