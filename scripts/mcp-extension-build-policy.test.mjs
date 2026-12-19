import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { test } from "node:test";

const BUILD = "cargo build --locked --workspace --bin fallow-connect --bin fallow-coverage";
const WORKSPACE_TESTS =
  /^(?!\s*#).*cargo (?:test|nextest run|llvm-cov(?! clean))\b(?=[^\n]* --workspace\b)/mu;

/** The `[name, text]` pairs of the jobs in one workflow file. */
const workflowJobs = (source) => {
  const [, jobs = ""] = source.split(/^jobs:$/mu);
  return jobs
    .split(/^(?= {2}[\w-]+:$)/mu)
    .map((text) => [text.match(/^ {2}([\w-]+):$/mu)?.[1], text])
    .filter(([name]) => name);
};

const workspaceTestJobs = readdirSync(".github/workflows")
  .filter((file) => /\.ya?ml$/u.test(file))
  .flatMap((file) =>
    workflowJobs(readFileSync(`.github/workflows/${file}`, "utf8")).map(([name, text]) => ({
      id: `${file}/${name}`,
      text,
      testsAt: text.search(WORKSPACE_TESTS),
    })),
  )
  .filter(({ testsAt }) => testsAt !== -1);

test("the policy finds each job that runs the workspace tests", () => {
  const ids = workspaceTestJobs.map(({ id }) => id);
  for (const id of [
    "ci.yml/check",
    "coverage.yml/coverage",
    "release-validation.yml/windows-verify",
    "release-validation.yml/arm64-verify",
  ]) {
    assert.ok(ids.includes(id), `${id} must run the workspace tests`);
  }
});

// The MCP tests fail when the two extension executables are missing, and a
// workspace test run does not build them.
test("each job builds the MCP extensions before the workspace tests", () => {
  for (const { id, text, testsAt } of workspaceTestJobs) {
    const buildAt = text.indexOf(`        run: ${BUILD}\n`);
    assert.ok(buildAt !== -1 && buildAt < testsAt, `${id} must run \`${BUILD}\` before its tests`);
  }
});

// cargo-llvm-cov has its own target directory, and the tests look for the
// executables next to their own binary.
test("the coverage job copies the MCP extensions after the clean step", () => {
  const { text } = workspaceTestJobs.find(({ id }) => id === "coverage.yml/coverage");
  assert.match(
    text,
    /cargo llvm-cov clean --workspace\n[^]*cp target\/debug\/fallow-connect target\/debug\/fallow-coverage target\/llvm-cov-target\/debug\/\n\s+cargo llvm-cov --no-clean --workspace/u,
  );
});
