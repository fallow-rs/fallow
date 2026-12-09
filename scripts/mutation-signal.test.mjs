import assert from "node:assert/strict";
import { mkdirSync, symlinkSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";

import { makeTempDir } from "./lib/temp-dir.mjs";
import {
  addedLines,
  checkFixtureRuns,
  classifyCommit,
  confirmFlagged,
  countTestImports,
  detectRunner,
  errorClass,
  factA,
  factB,
  factC,
  filterPatch,
  installCommands,
  isInside,
  isolatedEnv,
  isSourceFile,
  isTestFile,
  packageDirectory,
  parseArgs,
  parseLog,
  redactPaths,
  runKey,
  runnableTests,
  selectCommits,
  summarize,
  summarizeRepeats,
  testVerdict,
  wilson,
  withVerdicts,
} from "./mutation-signal.mjs";

test("test and source files follow the frozen path rules", () => {
  assert.equal(isTestFile("src/a.test.ts"), true);
  assert.equal(isTestFile("test/helpers.ts"), true);
  assert.equal(isTestFile("src/__tests__/a.js"), true);
  assert.equal(isTestFile("src/a.ts"), false);
  assert.equal(isSourceFile("src/a.ts"), true);
  assert.equal(isSourceFile("src/a.test.ts"), false);
  assert.equal(isSourceFile("src/a.d.ts"), false);
  assert.equal(isSourceFile("vitest.config.ts"), false);
  assert.equal(isSourceFile("docs/example.js"), false);
  assert.equal(isSourceFile("README.md"), false);
});

test("classifyCommit needs a fix subject, a source file and a test file", () => {
  const files = ["src/a.ts", "test/a.test.ts"];
  assert.equal(classifyCommit({ subject: "fix: a", files }), "fix-with-test");
  assert.equal(classifyCommit({ subject: "fix(core)!: a", files }), "fix-with-test");
  assert.equal(classifyCommit({ subject: "Fix a", files }), "fix-with-test");
  assert.equal(classifyCommit({ subject: "Fixing BitSet.select", files }), "fix-with-test");
  assert.equal(classifyCommit({ subject: "Fixes #12", files }), "fix-with-test");
  assert.equal(classifyCommit({ subject: "fixed a", files }), "fix-with-test");
  assert.equal(classifyCommit({ subject: "fixture: a", files }), "other");
  assert.equal(classifyCommit({ subject: "fixup! a", files }), "other");
  assert.equal(classifyCommit({ subject: "feat: a", files }), "other");
  assert.equal(classifyCommit({ subject: "fix: a", files: ["src/a.ts"] }), "fix-without-test");
  assert.equal(classifyCommit({ subject: "fix: a", files: ["test/a.test.ts"] }), "other");
});

test("parseLog reads the header and the files of each commit", () => {
  const text =
    "\0aaa\tppp\t2026-01-01T00:00:00Z\tfix: one\tmore\n\nsrc/a.ts\ntest/a.test.ts\n" +
    "\0bbb\tp1 p2\t2026-01-02T00:00:00Z\tMerge\n";
  assert.deepEqual(parseLog(text), [
    {
      sha: "aaa",
      parents: ["ppp"],
      date: "2026-01-01T00:00:00Z",
      subject: "fix: one\tmore",
      files: ["src/a.ts", "test/a.test.ts"],
    },
    {
      sha: "bbb",
      parents: ["p1", "p2"],
      date: "2026-01-02T00:00:00Z",
      subject: "Merge",
      files: [],
    },
  ]);
});

test("selectCommits leaves out merges and late commits and caps the oldest first", () => {
  const commit = (sha, extra = {}) => ({
    sha,
    parents: ["p"],
    date: "2026-01-01T00:00:00Z",
    subject: "fix: x",
    files: ["src/a.ts", "test/a.test.ts"],
    ...extra,
  });
  const commits = [
    commit("merge", { parents: ["a", "b"] }),
    commit("late", { date: "2027-01-01T00:00:00Z" }),
    commit("untested", { files: ["src/a.ts"] }),
    ...["1", "2", "3", "4", "5", "6"].map((sha) => commit(sha)),
  ];
  const selection = selectCommits(commits);
  assert.deepEqual(
    selection.selected.map((item) => item.sha),
    ["1", "2", "3", "4", "5"],
  );
  assert.equal(selection.fixWithTest, 6);
  assert.equal(selection.fixWithoutTest, 1);
});

test("detectRunner follows the auto selection order of fallow mutation", () => {
  const none = { vitest: 0, bun: 0, node: 0 };
  assert.equal(detectRunner({ devDependencies: { vitest: "4" } }, { ...none, node: 9 }), "vitest");
  assert.equal(detectRunner({}, { vitest: 2, bun: 0, node: 2 }), "vitest");
  assert.equal(detectRunner({}, { vitest: 0, bun: 2, node: 2 }), "bun-test");
  assert.equal(detectRunner({}, { vitest: 0, bun: 1, node: 2 }), "node-test");
  assert.equal(detectRunner({ devDependencies: { "vite-plus": "1" } }, none), "vitest");
  assert.equal(detectRunner({}, none, new Set(["bun.lock"])), "bun-test");
  const marked = {
    scripts: {
      test: "npm run test:specs && npm run test:unit",
      "test:unit": "node --test --test-reporter=spec test/unit/*.test.js",
    },
  };
  assert.equal(detectRunner(marked, none), "node-test");
  assert.equal(detectRunner({ scripts: { test: "npx borp --coverage" } }, none), "node-test");
  assert.equal(
    detectRunner({ scripts: { test: "jest" }, devDependencies: { jest: "29" } }, none),
    null,
  );
  assert.equal(detectRunner(null, none), null);
});

test("countTestImports counts each test file once per test module", () => {
  const grep = [
    "abc:test/a.test.ts:from 'vitest'",
    'abc:test/a.test.ts:from "vitest"',
    "abc:test/b.test.ts:import 'node:test'",
    "abc:src/helper.ts:from 'vitest'",
    "abc:test/c.test.ts:from 'vite-plus/test'",
    "abc:test/d.test.ts:require('bun:test')",
    "abc:.github/scripts/classify.test.cjs:require('node:test')",
    "abc:node_modules/x/test/y.test.js:from 'vitest'",
  ].join("\n");
  assert.deepEqual(countTestImports(grep), { vitest: 2, bun: 1, node: 1 });
  assert.deepEqual(countTestImports(""), { vitest: 0, bun: 0, node: 0 });
});

test("packageDirectory picks the nearest shared package or the root", () => {
  const tree = new Set(["package.json", "packages/a/package.json", "packages/b/package.json"]);
  assert.equal(
    packageDirectory(["packages/a/src/x.ts", "packages/a/test/x.test.ts"], tree),
    "packages/a",
  );
  assert.equal(packageDirectory(["packages/a/src/x.ts", "packages/b/src/y.ts"], tree), "");
  assert.equal(packageDirectory(["src/x.ts"], tree), "");
});

test("addedLines gives the new-side line numbers of each file", () => {
  const patch = [
    "diff --git a/src/a.ts b/src/a.ts",
    "--- a/src/a.ts",
    "+++ b/src/a.ts",
    "@@ -1,3 +1,4 @@",
    " keep",
    "-old",
    "+new one",
    "+new two",
    " keep",
    "@@ -10,2 +11,1 @@",
    "-gone",
    " keep",
    "\\ No newline at end of file",
    "diff --git a/src/b.ts b/src/b.ts",
    "--- a/src/b.ts",
    "+++ /dev/null",
    "@@ -1 +0,0 @@",
    "-x",
  ].join("\n");
  const lines = addedLines(patch);
  assert.deepEqual([...lines.keys()], ["src/a.ts"]);
  assert.deepEqual([...lines.get("src/a.ts")], [2, 3]);
});

test("filterPatch keeps renamed sources under their parent name", () => {
  const patch = [
    "diff --git a/src/new.ts b/src/old.ts",
    "similarity index 90%",
    "rename from src/new.ts",
    "rename to src/old.ts",
    "--- a/src/new.ts",
    "+++ b/src/old.ts",
    "@@ -1 +1 @@",
    "-a",
    "+b",
    "diff --git a/test/a.test.ts b/test/a.test.ts",
    "--- a/test/a.test.ts",
    "+++ b/test/a.test.ts",
    "@@ -1 +1 @@",
    "-x",
    "+y",
    "",
  ].join("\n");
  const kept = filterPatch(patch, (path) => !path.startsWith("test/"));
  assert.match(kept, /\+\+\+ b\/src\/old\.ts/u);
  assert.doesNotMatch(kept, /a\.test\.ts/u);
  assert.deepEqual([...addedLines(kept).keys()], ["src/old.ts"]);
});

test("factA decides a miss only when each mutant on the lines is detected", () => {
  const lines = new Map([["src/a.ts", new Set([2, 3])]]);
  const mutant = (id, line, status, extra = {}) => ({
    mutant_id: id,
    file: "src/a.ts",
    line,
    status,
    ...extra,
  });
  const report = (mutants) => ({ completion: { status: "complete" }, mutants });
  assert.equal(
    factA(report([mutant("m1", 2, "survived"), mutant("m2", 9, "killed")]), lines).verdict,
    "hit",
  );
  assert.equal(factA(report([mutant("m1", 3, "no_coverage")]), lines).verdict, "hit");
  assert.equal(
    factA(report([mutant("m1", 2, "killed"), mutant("m2", 9, "survived")]), lines).verdict,
    "miss",
  );
  assert.equal(
    factA(report([mutant("m1", 2, "killed"), mutant("m2", 3, "runtime_error")]), lines).verdict,
    "undecided",
  );
  assert.equal(factA(report([mutant("m1", 2, "pending")]), lines).verdict, "undecided");
  assert.equal(factA(report([mutant("m1", 9, "survived")]), lines).verdict, "no-mutants");
  const result = factA(
    report([
      mutant("m2", 3, "killed", {
        killed_by: "test/a.test.ts::case",
        killing_tests: ["test/b.test.ts::x"],
      }),
      mutant("m1", 2, "survived"),
    ]),
    lines,
  );
  assert.deepEqual(result.counts, { killed: 1, survived: 1 });
  assert.deepEqual(result.statuses, { m1: "survived", m2: "killed" });
  assert.deepEqual(result.killers, { m2: ["test/a.test.ts", "test/b.test.ts"] });
});

test("confirmFlagged needs a changed test file among the killers", () => {
  const a = { verdict: "hit", statuses: { m1: "survived", m2: "no_coverage", m3: "killed" } };
  const changed = ["test/new.test.ts"];
  assert.equal(confirmFlagged({ verdict: "miss", statuses: {} }, null, changed), null);
  assert.deepEqual(confirmFlagged(a, null, changed), { verdict: "error" });
  assert.deepEqual(confirmFlagged(a, { verdict: "error", reason: "x" }, changed), {
    verdict: "error",
  });
  const byNew = {
    statuses: { m1: "survived", m2: "timeout", m3: "killed" },
    killers: { m2: ["test/new.test.ts"], m3: ["test/old.test.ts"] },
  };
  assert.deepEqual(confirmFlagged(a, byNew, changed), {
    verdict: "confirmed",
    flagged: 2,
    killed_by_changed_tests: 1,
  });
  const byOld = {
    statuses: { m1: "killed", m2: "survived" },
    killers: { m1: ["test/old.test.ts"] },
  };
  assert.deepEqual(confirmFlagged(a, byOld, changed), {
    verdict: "unconfirmed",
    flagged: 2,
    killed_by_changed_tests: 0,
  });
  assert.deepEqual(confirmFlagged(a, { statuses: { m3: "killed" }, killers: {} }, changed), {
    verdict: "error",
  });
});

test("factB and factC derive the verdicts from the test runs", () => {
  assert.equal(factB({ revert: "pass", fix: "pass" }), "survived");
  assert.equal(factB({ revert: "fail", fix: "pass" }), "killed");
  assert.equal(factB({ revert: "timeout", fix: "pass" }), "error");
  assert.equal(factB({ revert: "fail", fix: "fail" }), "error");
  assert.equal(factC({ revert: "fail", fix: "pass", placebo: "fail" }), "fail-to-pass");
  assert.equal(factC({ revert: "fail", fix: "pass", placebo: "pass" }), "placebo-flip");
  assert.equal(factC({ revert: "fail", fix: "pass", placebo: "none" }), "no-placebo");
  assert.equal(factC({ revert: "pass", fix: "pass", placebo: "fail" }), "no-flip");
  assert.equal(factC({ revert: "fail", fix: "fail", placebo: "fail" }), "fails-on-fix");
  assert.equal(factC({ revert: "error", fix: "pass", placebo: "fail" }), "error");
  assert.equal(factC({ revert: "fail", fix: "timeout", placebo: "fail" }), "error");
});

test("testVerdict separates a run that could not start from a failing test", () => {
  const run = (status, output, extra = {}) =>
    testVerdict({ status, signal: null, output, ...extra });
  assert.equal(run(0, "ok"), "pass");
  assert.equal(run(1, "AssertionError: expected 1 to be 2"), "fail");
  assert.equal(
    run(1, "Error [ERR_MODULE_NOT_FOUND]: Cannot find module '/w/js-yaml/dist/js-yaml.mjs'"),
    "error",
  );
  assert.equal(run(1, 'Error: Failed to resolve entry for package "seroval"'), "error");
  assert.equal(run(1, "failed to load config from /w/vitest.config.ts"), "error");
  assert.equal(run(1, "No test files found, exiting with code 1"), "error");
  assert.equal(run(1, 'Failed to resolve import "./new-helper" from "test/a.test.ts"'), "fail");
  assert.equal(run(null, "", { signal: "SIGTERM" }), "timeout");
  assert.equal(run(null, "", { error: { code: "ENOENT" } }), "error");
});

test("errorClass sorts the messages of failed runs", () => {
  assert.equal(
    errorClass("vitest 3.2.6 is not supported; the supported range is >=4.1.0"),
    "runner-version",
  );
  assert.equal(
    errorClass("the mutation companion init failed: config-load-failed: x"),
    "config-load",
  );
  assert.equal(
    errorClass(
      "no mutant has a test result, because the test suite fails with no active mutant: a",
    ),
    "baseline-failure",
  );
  assert.equal(
    errorClass("the mutation companion init failed: runner-not-found: vitest is not installed"),
    "runner-not-found",
  );
  assert.equal(errorClass("something else"), "other");
  assert.equal(errorClass(undefined), "other");
});

test("withVerdicts derives (b) and (c) from the saved test runs", () => {
  const tests = { revert: "fail", fix: "fail", placebo: "fail" };
  const commit = { status: "measured", b: "killed", c: "fails-on-fix", tests };
  assert.deepEqual(withVerdicts(commit), { ...commit, b: "error", c: "fails-on-fix" });
  const proven = { status: "measured", tests: { revert: "fail", fix: "pass", placebo: "fail" } };
  assert.equal(withVerdicts(proven).b, "killed");
  assert.equal(withVerdicts(proven).c, "fail-to-pass");
  assert.deepEqual(withVerdicts({ status: "unsupported-runner" }), {
    status: "unsupported-runner",
  });
});

test("redactPaths hides the work directory and the home directory", () => {
  const text = "Cannot find /h/u/.cache/w/work/a/x.js or /h/u/Library/y";
  assert.equal(
    redactPaths(text, "/h/u/.cache/w", "/h/u"),
    "Cannot find <workdir>/work/a/x.js or <home>/Library/y",
  );
});

test("isolatedEnv removes the Git variables that override git -C", () => {
  assert.deepEqual(
    isolatedEnv({
      GIT_DIR: "/repo/.git",
      GIT_WORK_TREE: "/repo",
      GIT_INDEX_FILE: "x",
      PATH: "/bin",
    }),
    { PATH: "/bin" },
  );
});

test("isInside compares real paths, not path prefixes", () => {
  const root = makeTempDir("mutation-signal-inside-");
  const repo = join(root, "repo");
  mkdirSync(join(repo, "..scratch"), { recursive: true });
  mkdirSync(join(root, "outside"), { recursive: true });
  symlinkSync(repo, join(root, "alias"));
  assert.equal(isInside(repo, join(repo, "..scratch")), true);
  assert.equal(isInside(repo, join(root, "alias", "work")), true);
  assert.equal(isInside(repo, repo), true);
  assert.equal(isInside(repo, join(root, "outside")), false);
  assert.equal(isInside(repo, join(root, "outside", "not-yet-made")), false);
});

test("runKey changes with each input that a saved result depends on", () => {
  const base = { fallowVersion: "3.55.0", timeBudget: "10m", repeats: 3 };
  const key = JSON.stringify(runKey(base));
  assert.equal(JSON.stringify(runKey({ ...base })), key);
  assert.notEqual(JSON.stringify(runKey({ ...base, fallowVersion: "3.56.0" })), key);
  assert.notEqual(JSON.stringify(runKey({ ...base, timeBudget: "5m" })), key);
  assert.notEqual(JSON.stringify(runKey({ ...base, repeats: 2 })), key);
});

test("runnableTests prefers named test files over helpers", () => {
  assert.deepEqual(runnableTests(["test/helpers.ts", "test/a.test.ts"]), ["test/a.test.ts"]);
  assert.deepEqual(runnableTests(["test/a.js"]), ["test/a.js"]);
  assert.deepEqual(runnableTests([]), []);
});

test("installCommands follows the lockfile and the package manager", () => {
  const first = (files, pkg = null) => {
    const step = installCommands(new Set(files), pkg)[0];
    return [step.command, ...step.args].join(" ");
  };
  assert.equal(first(["pnpm-lock.yaml"]), "pnpm install --frozen-lockfile --ignore-scripts");
  assert.equal(
    first(["pnpm-lock.yaml"], { packageManager: "pnpm@9.1.0" }),
    "corepack pnpm install --frozen-lockfile --ignore-scripts",
  );
  assert.equal(
    first([".yarn/releases/yarn-4.1.0.cjs", "yarn.lock"]),
    "node .yarn/releases/yarn-4.1.0.cjs install --immutable --mode=skip-build",
  );
  assert.equal(first(["yarn.lock"]), "yarn install --frozen-lockfile --ignore-scripts");
  assert.equal(
    first(["yarn.lock"], { packageManager: "yarn@4.5.0+sha512.abc" }),
    "corepack yarn install --immutable --mode=skip-build",
  );
  assert.equal(
    first(["yarn.lock"], { packageManager: "yarn@1.22.22" }),
    "corepack yarn install --frozen-lockfile --ignore-scripts",
  );
  assert.equal(first(["bun.lock"]), "bun install --frozen-lockfile --ignore-scripts");
  assert.equal(first(["package-lock.json"]), "npm ci --ignore-scripts --no-audit --no-fund");
  assert.equal(first([]), "npm install --ignore-scripts --no-audit --no-fund");
  assert.equal(installCommands(new Set([]), null).length, 1);
});

test("wilson gives a bounded interval and null for no data", () => {
  assert.deepEqual(wilson(0, 0), { rate: null, low: null, high: null });
  const interval = wilson(5, 10);
  assert.equal(interval.rate, 0.5);
  assert.ok(interval.low > 0.18 && interval.low < 0.25);
  assert.ok(interval.high > 0.75 && interval.high < 0.82);
  assert.equal(wilson(10, 10).high, 1);
});

test("summarize counts verdicts and rates over measured commits", () => {
  const measured = (a, b, c) => ({ status: "measured", a: { verdict: a }, b, c });
  const summary = summarize([
    {
      fix_with_test: 3,
      fix_without_test: 1,
      commits: [
        measured("hit", "killed", "fail-to-pass"),
        measured("miss", "survived", "no-flip"),
        measured("no-mutants", "killed", "fail-to-pass"),
        measured("error", "error", "fails-on-fix"),
        { status: "unsupported-runner" },
      ],
    },
    { fix_with_test: 0, fix_without_test: 2, commits: [] },
  ]);
  assert.equal(summary.projects, 2);
  assert.equal(summary.projects_with_selection, 1);
  assert.equal(summary.selected, 5);
  assert.deepEqual(summary.status, { measured: 4, "unsupported-runner": 1 });
  assert.equal(summary.rates.a_hit_of_decided.total, 2);
  assert.equal(summary.rates.a_hit_of_decided.hits, 1);
  assert.equal(summary.rates.a_hit_of_measured.total, 3);
  assert.equal(summary.rates.b_revert_survives.hits, 1);
  assert.equal(summary.rates.c_fail_to_pass.hits, 2);
  assert.equal(summary.rates.c_fail_to_pass.total, 3);
  assert.equal(summary.rates.a_hit_given_c_fail_to_pass.total, 1);
  assert.equal(summary.rates.a_hit_given_c_fail_to_pass.hits, 1);
});

test("summarizeRepeats flags any change of a verdict or a mutant status", () => {
  const first = {
    sha: "s",
    a: { verdict: "hit", statuses: { m1: "survived" } },
    b: "killed",
    c: "fail-to-pass",
    tests: { revert: "fail", fix: "pass", placebo: "fail" },
  };
  const same = {
    a: { verdict: "hit", statuses: { m1: "survived" } },
    tests: { revert: "fail", fix: "pass", placebo: "fail" },
  };
  assert.equal(summarizeRepeats("p", first, [same, same]).stable, true);
  const flipped = {
    a: { verdict: "miss", statuses: { m1: "killed" } },
    tests: { revert: "fail", fix: "pass", placebo: "fail" },
  };
  const summary = summarizeRepeats("p", first, [same, flipped]);
  assert.equal(summary.stable, false);
  assert.deepEqual(summary.mutant_status_differences, [0, 1]);
  assert.deepEqual(summary.a_verdicts, ["hit", "hit", "miss"]);
  const placeboFlip = { ...same, tests: { revert: "fail", fix: "pass", placebo: "pass" } };
  const control = summarizeRepeats("p", first, [same, placeboFlip]);
  assert.equal(control.stable, false);
  assert.deepEqual(control.c_verdicts, ["fail-to-pass", "fail-to-pass", "placebo-flip"]);
});

test("checkFixtureRuns needs identical runs and the expected values", () => {
  const run = { ratios: [4.4999, 4.4801], readable: [true, false] };
  const expected = { ratios: [4.5, 4.48], readable: [true, false] };
  assert.equal(checkFixtureRuns([run, run, run], expected).pass, true);
  assert.equal(checkFixtureRuns([run, { ...run, ratios: [4.5, 4.5] }], expected).pass, false);
  assert.equal(checkFixtureRuns([run, null], expected).pass, false);
  assert.equal(checkFixtureRuns([run], { ratios: [4.49, 4.49] }).pass, false);
  assert.equal(
    checkFixtureRuns([{ ratios: [4.49, 4.49], readable: [false, false] }], { ratios: [4.49, 4.49] })
      .pass,
    true,
  );
});

test("parseArgs reads flags and refuses unknown or empty flags", () => {
  const options = parseArgs(["measure", "--projects", "a,b", "--repeats", "2", "--fresh"]);
  assert.equal(options.command, "measure");
  assert.deepEqual(options.projects, ["a", "b"]);
  assert.equal(options.repeats, 2);
  assert.equal(options.fresh, true);
  assert.throws(() => parseArgs(["measure", "--nope", "1"]), /invalid flag/u);
  assert.throws(() => parseArgs(["measure", "--bin"]), /invalid flag/u);
});
