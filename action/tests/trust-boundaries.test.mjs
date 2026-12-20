import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import {
  mkdtempSync,
  mkdirSync,
  writeFileSync,
  readFileSync,
  symlinkSync,
  rmSync,
  chmodSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { test } from "node:test";

const scripts = resolve(dirname(fileURLToPath(import.meta.url)), "../scripts");
const TEST_TIMEOUT_MS = 15000;
const cleanResult = readFileSync(resolve(scripts, "../tests/fixtures/dead-code-clean.json"), "utf8");
const fixture = (t) => {
  const root = mkdtempSync(join(tmpdir(), "fallow-artifacts-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const work = join(root, "work");
  const bin = join(root, "bin");
  mkdirSync(work);
  mkdirSync(bin);
  writeFileSync(join(root, "clean.json"), cleanResult);
  writeFileSync(join(bin, "fallow"), '#!/bin/sh\ncat "$MOCK_CLEAN_RESULT"\n', { mode: 0o755 });
  writeFileSync(join(bin, "gh"), '#!/bin/sh\nprintf "diff --git a/src/a.ts b/src/a.ts\\n"\n', {
    mode: 0o755,
  });
  const run = (script, extra = {}) =>
    spawnSync("bash", [join(scripts, script)], {
      cwd: work,
      encoding: "utf8",
      timeout: TEST_TIMEOUT_MS,
      env: {
        ...process.env,
        PATH: `${bin}:${process.env.PATH}`,
        MOCK_CLEAN_RESULT: join(root, "clean.json"),
        GITHUB_OUTPUT: join(root, "output"),
        GITHUB_ENV: join(root, "env"),
        GITHUB_STEP_SUMMARY: join(root, "summary"),
        INPUT_ROOT: ".",
        INPUT_COMMAND: "dead-code",
        INPUT_FORMAT: "json",
        ...extra,
      },
    });
  return { root, work, run };
};

test("analysis refuses a result symlink before overwriting its target", (t) => {
  const { root, work, run } = fixture(t);
  const sentinel = join(root, "sentinel");
  writeFileSync(sentinel, "keep these bytes\n");
  symlinkSync(sentinel, join(work, "fallow-results.json"));
  const result = run("analyze.sh");
  assert.equal(readFileSync(sentinel, "utf8"), "keep these bytes\n");
  assert.equal(result.status, 2, result.stdout + result.stderr);
});

test("analysis error message stays one escaped error command", (t) => {
  const { root, run } = fixture(t);
  const errorResult = join(root, "error.json");
  writeFileSync(
    errorResult,
    JSON.stringify({ protocol_version: 1, error: true, message: "bad key `x\r\n::warning::injected`", exit_code: 2 }),
  );
  const result = run("analyze.sh", { MOCK_CLEAN_RESULT: errorResult });
  assert.equal(result.status, 2, result.stdout + result.stderr);
  assert.match(result.stdout, /^::error::bad key `x%0D%0A::warning::injected`$/m);
  assert.doesNotMatch(result.stdout + result.stderr, /^::warning::injected/m);
});

// The runner reads a legacy `##[command]` anywhere in a line and splits a
// line at a bare CR, so replayed text must sit inside a stop-commands pause.
const commandsOutsidePause = (output) => {
  const lines = output.split(/\r\n|\r|\n/);
  let token = null;
  return lines.filter((line) => {
    if (token !== null) {
      if (line === `::${token}::`) token = null;
      return false;
    }
    const pause = /^::stop-commands::([0-9a-f]{32})$/.exec(line);
    if (pause) {
      token = pause[1];
      return false;
    }
    // The runner tries a `::command::` line before the legacy form.
    if (/^\s*::/.test(line)) return !/^\s*::(debug::|error::Fallow failed to run$)/.test(line);
    return line.includes("##[");
  });
};

test("analysis replays raw output of a failed run inside a command pause", (t) => {
  const { root, run } = fixture(t);
  writeFileSync(
    join(root, "bin", "fallow"),
    "#!/bin/sh\nprintf 'config error\\r::warning::from-cr\\n##[set-output name=issues;]9\\n' >&2\nprintf 'not json\\n::warning::from-stdout\\n'\nexit 2\n",
    { mode: 0o755 },
  );
  const result = run("analyze.sh");
  assert.equal(result.status, 2, result.stdout + result.stderr);
  assert.match(result.stdout, /^::error::Fallow failed to run$/m);
  assert.match(result.stdout, /^::stop-commands::[0-9a-f]{32}$/m);
  assert.match(result.stdout, /from-cr/);
  assert.match(result.stdout, /from-stdout/);
  assert.deepEqual(commandsOutsidePause(result.stdout + "\n" + result.stderr), []);
});

test("analysis replays stderr of a successful run as escaped debug lines", (t) => {
  const { root, run } = fixture(t);
  writeFileSync(
    join(root, "bin", "fallow"),
    "#!/bin/sh\nprintf 'note\\r::warning::from-cr\\n' >&2\ncat \"$MOCK_CLEAN_RESULT\"\n",
    { mode: 0o755 },
  );
  const result = run("analyze.sh");
  assert.equal(result.status, 0, result.stdout + result.stderr);
  assert.match(result.stdout + result.stderr, /::debug::note%0D::warning::from-cr/);
  assert.deepEqual(commandsOutsidePause(result.stdout + "\n" + result.stderr), []);
});

const outputs = {
  "analyze.sh": [
    "fallow-results.json",
    "fallow-results-scoped.json",
    "fallow-results.sarif",
    "fallow-stderr.log",
    "fallow-changed-files.json",
    "fallow-pr.diff",
  ],
  "comment.sh": [
    "fallow-pr-comment.md",
    "fallow-pr-comment-envelope.json",
    "fallow-pr-decision.json",
    "fallow-pr-details.json",
    "fallow-comment-stderr.log",
    "fallow-pr-comment-plan.json",
  ],
  "check-run.sh": [
    "fallow-pr-decision.json",
    "fallow-pr-details.json",
    "fallow-check-run-render-stderr.log",
    "fallow-check-run.json",
    "fallow-check-run-stderr.log",
    "fallow-check-run-decision.json",
  ],
  "review.sh": [
    "fallow-review.json",
    "fallow-review-stderr.log",
    "fallow-review-post.json",
    "fallow-review-post-stderr.log",
  ],
  "mutation.sh": [
    "fallow-mutation.json",
    "fallow-mutation-tasks.json",
    "fallow-mutation-status.json",
    "fallow-mutation-section.md",
    "fallow-mutation-stderr.log",
  ],
};
const postingEnv = {
  GH_TOKEN: "test-token",
  GH_REPO: "test/repo",
  PR_NUMBER: "1",
  EVENT_NAME: "pull_request",
  PR_HEAD_SHA: "abc1234",
};

for (const [script, names] of Object.entries(outputs)) {
  test(`${script} preflights every destination before writing artifacts`, (t) => {
    const { root, work, run } = fixture(t);
    const sentinel = join(root, "sentinel");
    if (script === "comment.sh" || script === "check-run.sh" || script === "review.sh") {
      writeFileSync(join(work, "fallow-results.json"), cleanResult);
    }
    writeFileSync(sentinel, "untouched\n");
    for (const name of names) {
      symlinkSync(sentinel, join(work, name));
      const result = run(script, postingEnv);
      assert.equal(readFileSync(sentinel, "utf8"), "untouched\n", name);
      assert.equal(result.status, 2, `${name}: ${result.stdout}${result.stderr}`);
      assert.match(
        result.stderr + result.stdout,
        /::error::Artifact paths must not contain symlinks/,
      );
      rmSync(join(work, name));
    }
  });

  test(`${script} refuses a symlinked artifact parent`, (t) => {
    const { root, work, run } = fixture(t);
    const outside = join(root, "outside");
    mkdirSync(outside);
    writeFileSync(join(outside, names[0]), "keep this artifact\n");
    symlinkSync(outside, join(work, "artifacts"));
    const result = run(script, {
      ...postingEnv,
      INPUT_ARTIFACTS_DIR: "artifacts/nested",
      FALLOW_ARTIFACTS_DIR: "artifacts",
    });
    assert.equal(readFileSync(join(outside, names[0]), "utf8"), "keep this artifact\n");
    assert.equal(result.status, 2, result.stdout + result.stderr);
  });
}

for (const script of ["summary.sh", "annotate.sh"]) {
  test(`${script} rejects a scoped-result symlink`, (t) => {
    const { root, work, run } = fixture(t);
    const sentinel = join(root, "sentinel");
    writeFileSync(sentinel, "keep scoped target\n");
    writeFileSync(join(work, "fallow-results.json"), '{"unused_files":[{"path":"src/a.ts"}]}');
    writeFileSync(join(work, "fallow-changed-files.json"), '["src/a.ts"]');
    symlinkSync(sentinel, join(work, "fallow-results-scoped.json"));
    const result = run(script, {
      CHANGED_SINCE: "main",
      FALLOW_COMMAND: "dead-code",
      GITHUB_STEP_SUMMARY: join(root, "summary"),
    });
    assert.equal(readFileSync(sentinel, "utf8"), "keep scoped target\n");
    assert.equal(result.status, 2, result.stdout + result.stderr);
  });
}

test("analysis rejects dangling links, internal links, directories and FIFOs", (t) => {
  const { work, run } = fixture(t);
  const output = join(work, "fallow-results.json");
  for (const kind of ["dangling", "internal", "directory", "fifo"]) {
    if (kind === "dangling") symlinkSync(join(work, "missing"), output);
    if (kind === "internal") {
      writeFileSync(join(work, "source.ts"), "export const keep = true;\n");
      symlinkSync(join(work, "source.ts"), output);
    }
    if (kind === "directory") mkdirSync(output);
    if (kind === "fifo") assert.equal(spawnSync("mkfifo", [output]).status, 0);
    const result = run("analyze.sh");
    assert.equal(result.status, 2, `${kind}: ${result.stdout}${result.stderr}`);
    rmSync(output, { recursive: true });
  }
  assert.equal(readFileSync(join(work, "source.ts"), "utf8"), "export const keep = true;\n");
});

test("analysis creates and replaces regular artifacts in default and nested directories", (t) => {
  const { work, run } = fixture(t);
  for (const dir of [".", "reports/nested"]) {
    for (const iteration of [1, 2]) {
      if (iteration === 2) {
        writeFileSync(join(work, dir, "fallow-results.json"), '{"total_findings":99}');
      }
      const result = run("analyze.sh", { INPUT_ARTIFACTS_DIR: dir });
      assert.equal(result.status, 0, `${iteration}: ${result.stdout}${result.stderr}`);
      assert.equal(
        JSON.parse(readFileSync(join(work, dir, "fallow-results.json"), "utf8")).total_findings,
        0,
      );
    }
  }
});

test("invalid explicit version is escaped in both the notice and error", (t) => {
  const { run } = fixture(t);
  const result = run("install.sh", {
    FALLOW_INSTALL_DRY_RUN: "true",
    FALLOW_VERSION: "bad%\r\n::error::injected",
  });
  assert.equal(result.status, 2);
  assert.match(result.stdout, /::error::Invalid version specifier: bad%25%0D%0A::error::injected/);
  assert.doesNotMatch(result.stdout, /^::error::injected/m);
  assert.doesNotMatch(result.stdout, /DRY RUN: npm install/);
});

test("mutation refuses an unsafe output even when it contains an old successful status", (t) => {
  const { work, run } = fixture(t);
  mkdirSync(join(work, "outside"));
  writeFileSync(
    join(work, "outside/fallow-mutation-status.json"),
    '{"outcome":"ok","completion":"complete","clean":true}',
  );
  symlinkSync(join(work, "outside"), join(work, "artifacts"));
  const result = run("mutation.sh", { FALLOW_ARTIFACTS_DIR: "artifacts" });
  assert.equal(result.status, 2, result.stdout + result.stderr);
  assert.doesNotMatch(result.stdout, /Mutation testing: ok/);
});

test("analysis refuses unwritable destinations and uncreatable parents", (t) => {
  const { work, run } = fixture(t);
  const output = join(work, "fallow-results.json");
  writeFileSync(output, "keep read-only output\n");
  chmodSync(output, 0o444);
  try {
    const result = run("analyze.sh");
    assert.equal(result.status, 2, result.stdout + result.stderr);
    assert.equal(readFileSync(output, "utf8"), "keep read-only output\n");
  } finally {
    chmodSync(output, 0o644);
  }
  writeFileSync(join(work, "blocked"), "keep parent file\n");
  const result = run("analyze.sh", { INPUT_ARTIFACTS_DIR: "blocked/nested" });
  assert.equal(result.status, 2, result.stdout + result.stderr);
  assert.equal(readFileSync(join(work, "blocked"), "utf8"), "keep parent file\n");
});

test("an empty version ignores a project dependency with workflow commands", (t) => {
  const { work, run } = fixture(t);
  writeFileSync(
    join(work, "package.json"),
    JSON.stringify({ devDependencies: { fallow: "bad%\r\n::error::injected" } }),
  );
  const result = run("install.sh", { FALLOW_INSTALL_DRY_RUN: "true", FALLOW_VERSION: "" });
  assert.equal(result.status, 0, result.stdout + result.stderr);
  assert.doesNotMatch(result.stdout, /injected/);
  assert.match(result.stdout, /fallow@\^4/);
});

test("scope and analysis refuse unsafe action artifacts manifests", (t) => {
  const { root, work, run } = fixture(t);
  const runnerTemp = join(root, "runner-temp");
  const scopeDir = join(runnerTemp, "fallow-scope");
  mkdirSync(scopeDir, { recursive: true });

  const sentinel = join(root, "sentinel");
  const manifestLink = join(scopeDir, "action-artifacts.link");
  const outsideRegular = join(work, "README.md");
  const symlinkedParent = join(root, "scope-link");
  const validManifest = join(scopeDir, "action-artifacts.real");
  writeFileSync(sentinel, "keep manifest target\n");
  writeFileSync(outsideRegular, "keep readme\n");
  writeFileSync(validManifest, "");
  symlinkSync(sentinel, manifestLink);
  symlinkSync(scopeDir, symlinkedParent);

  for (const [label, candidate, targetFile, expectedContent] of [
    ["symlink manifest inside scope dir", manifestLink, sentinel, "keep manifest target\n"],
    ["regular file outside scope dir", outsideRegular, outsideRegular, "keep readme\n"],
    [
      "manifest via symlinked parent",
      join(symlinkedParent, "action-artifacts.real"),
      validManifest,
      "",
    ],
  ]) {
    for (const [script, extra] of [
      ["scope.sh", { RUNNER_TEMP: runnerTemp, FALLOW_ACTION_ARTIFACTS_MANIFEST: candidate }],
      [
        "analyze.sh",
        {
          RUNNER_TEMP: runnerTemp,
          FALLOW_SCOPE_CHANGED_SINCE: "",
          FALLOW_ARTIFACTS_DIR: ".",
          FALLOW_ACTION_ARTIFACTS_MANIFEST: candidate,
        },
      ],
    ]) {
      const result = run(script, extra);
      assert.equal(result.status, 2, `${label} (${script}): ${result.stdout}${result.stderr}`);
      assert.match(result.stdout + result.stderr, /Invalid FALLOW_ACTION_ARTIFACTS_MANIFEST/);
      assert.equal(readFileSync(targetFile, "utf8"), expectedContent, `${label} (${script})`);
    }
  }
});
