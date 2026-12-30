import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import {
  chmodSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";

import { assertScopesAgree, lintScopes, stagedLintTargets } from "./js-lint-scopes.mjs";

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const packageJson = JSON.parse(readFileSync(join(repoRoot, "package.json"), "utf8"));
const helper = join(repoRoot, "scripts/js-lint-scopes.mjs");

const withScript = (name, replace) => ({
  ...packageJson,
  scripts: { ...packageJson.scripts, [name]: replace(packageJson.scripts[name]) },
});

test("lint:js holds the scope list", () => {
  const scopes = lintScopes(packageJson);
  assert.ok(scopes.includes("scripts"));
  assert.ok(scopes.includes("commitlint.config.mjs"));
  assert.equal(
    scopes.some((scope) => scope.startsWith("-")),
    false,
  );
});

test("the lint and format scripts use the same scope list", () => {
  assertScopesAgree(packageJson);
});

test("a scope that only one script holds fails the check", () => {
  const drifted = withScript("fmt:js:check", (script) => `${script} new-tree`);
  assert.throws(() => assertScopesAgree(drifted), /fmt:js:check.*new-tree/su);

  const missing = withScript("fmt:js", (script) => script.replace(" scripts ", " "));
  assert.throws(() => assertScopesAgree(missing), /fmt:js\b.*scripts/su);
});

test("staged paths are filtered to JavaScript files inside a scope", () => {
  const scopes = ["npm", "editors/vscode/src", "commitlint.config.mjs"];
  const staged = [
    "npm/fallow/index.js",
    "npm/fallow/README.md",
    "npmextra/index.js",
    "editors/vscode/src/extension.ts",
    "editors/vscode/test/extension.ts",
    "commitlint.config.mjs",
    "crates/cli/src/main.rs",
  ];
  assert.deepEqual(stagedLintTargets(staged, scopes), [
    "npm/fallow/index.js",
    "editors/vscode/src/extension.ts",
    "commitlint.config.mjs",
  ]);
});

test("the command line filters standard input with the package.json list", () => {
  const result = spawnSync(process.execPath, [helper, "--filter-staged"], {
    cwd: repoRoot,
    input: "scripts/vendor-skills.mjs\ncrates/cli/src/main.rs\nnot-a-scope/a.js\n",
    encoding: "utf8",
  });
  assert.equal(result.status, 0, result.stderr);
  assert.equal(result.stdout, "scripts/vendor-skills.mjs\n");
});

test("the pre-commit hook reads the scope list from the helper", () => {
  assert.match(readFileSync(join(repoRoot, "hk.pkl"), "utf8"), /scripts\/hook-js-lint\.sh/u);
  const hook = readFileSync(join(repoRoot, "scripts/hook-js-lint.sh"), "utf8");
  assert.match(hook, /node scripts\/js-lint-scopes\.mjs --filter-staged/u);
  assert.doesNotMatch(hook, /grep -E '\^\(npm\//u, "the hook must not hold its own copy");
});

// A rebase applies resolved conflicts without the pre-commit hook, so the
// pre-push hook checks every JavaScript file in the scopes.
test("the pre-push hook checks JavaScript files without a staged file", () => {
  const hooks = readFileSync(join(repoRoot, "hk.pkl"), "utf8");
  const prePush = /\n {2}\["pre-push"\] \{[\s\S]*?\n {2}\}/u.exec(hooks)?.[0] ?? "";
  assert.match(prePush, /sh scripts\/hook-js-lint\.sh --all/u);

  // A stub node records its arguments, so the test does not depend on the
  // format state of the checkout. The directory has no staged file, so
  // only the --all mode starts the checks.
  const dir = mkdtempSync(join(tmpdir(), "hook-js-lint-"));
  try {
    mkdirSync(join(dir, "node_modules"));
    mkdirSync(join(dir, "bin"));
    const marker = join(dir, "not-run");
    const calls = join(dir, "calls");
    const stub = join(dir, "bin", "node");
    writeFileSync(
      stub,
      `#!/bin/sh\n[ "$1" = --run ] || exec "${process.execPath}" "$@"\necho "$*" >> "${calls}"\necho "out $2"\n[ "$2" != "$FAILS" ]\n`,
    );
    chmodSync(stub, 0o755);
    const env = Object.fromEntries(
      Object.entries(process.env).filter(([name]) => !name.startsWith("GIT_")),
    );
    const run = (args, fails = "") =>
      spawnSync("sh", [join(repoRoot, "scripts/hook-js-lint.sh"), ...args], {
        cwd: dir,
        env: {
          ...env,
          FAILS: fails,
          GATE_NOT_RUN: marker,
          PATH: `${join(dir, "bin")}:${process.env.PATH}`,
          TMPDIR: dir,
        },
        encoding: "utf8",
      });

    const all = run(["--all"]);
    assert.equal(all.status, 0, all.stderr);
    // The two checks run at the same time, so their order can differ.
    assert.deepEqual(readFileSync(calls, "utf8").trim().split("\n").toSorted(), [
      "--run fmt:js:check",
      "--run lint:js",
    ]);
    for (const script of ["lint:js", "fmt:js:check"]) {
      const failed = run(["--all"], script);
      assert.equal(failed.status, 1, script);
      assert.match(failed.stdout, /out lint:js\nout fmt:js:check\n/u);
    }
    assert.deepEqual(readdirSync(dir).toSorted(), ["bin", "calls", "node_modules"]);

    rmSync(calls);
    symlinkSync(join(repoRoot, "scripts"), join(dir, "scripts"));
    assert.equal(spawnSync("git", ["init", "--quiet"], { cwd: dir, env }).status, 0);
    const unstaged = run([]);
    assert.equal(unstaged.status, 0, unstaged.stderr);
    assert.ok(existsSync(marker), "the skipped hook records the skip in its fixture");
    assert.equal(existsSync(calls), false, "without --all, no staged file means no check");
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
