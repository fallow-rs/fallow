import assert from "node:assert/strict";
import {
  existsSync,
  readdirSync,
  readFileSync,
  mkdirSync,
  mkdtempSync,
  copyFileSync,
  linkSync,
  writeFileSync,
  rmSync,
} from "node:fs";
import { spawnSync as runProcess } from "node:child_process";
import { tmpdir } from "node:os";
import { join, posix } from "node:path";
import { test } from "node:test";

import { CHANNEL_SKIPS } from "./release-channel.mjs";
import {
  hasWindowsSpecificCode,
  indentedBlock,
  isIgnoredLine,
  listedPaths,
  manifestOf,
  matchesListedPath,
  packageName,
  windowsFilterPaths,
  windowsLintedPackages,
} from "./lib/windows-path-filter.mjs";
import {
  checkCheckoutHardening,
  checkCredentialEnvironmentApproval,
  checkDependabotAutoMerge,
  checkDependabotCaller,
  checkExplicitPermissions,
  checkGitMaintenanceHardening,
  checkPackageManagerHardening,
  checkPinnedActionShas,
  checkPullRequestTriggers,
  checkReusableWorkflowCallerPermissions,
  commandSteps,
  dumpWorkflow,
  jobEnvironment,
  jobNeeds,
  matrixInclude,
  parseWorkflow,
  workflowJobs as parsedWorkflowJobs,
  workflowRunsTests,
  workflowTriggers,
} from "./lib/workflow-policy.mjs";

const readWorkflow = (path) => readFileSync(path, "utf8");
const readParsedWorkflow = (path) => parseWorkflow(readWorkflow(path), path);

const listWorkflowFiles = () =>
  readdirSync(".github/workflows")
    .filter((name) => /\.ya?ml$/u.test(name))
    .toSorted();

const listCompositeActionFiles = () => {
  const nested = readdirSync(".github/actions", { withFileTypes: true })
    .filter((entry) => entry.isDirectory())
    .map((entry) => join(".github/actions", entry.name, "action.yml"))
    .filter(existsSync)
    .toSorted();
  return existsSync("action.yml") ? ["action.yml", ...nested] : nested;
};

test("workflow block parser ignores blank lines and comments before a sibling", () => {
  const source = ["root:", "  value: true", "", "# note", "sibling:", "  value: false"].join("\n");

  assert.equal(indentedBlock(source, "root", 0), "root:\n  value: true\n\n# note");
});

test("workflow block parser rejects missing keys", () => {
  assert.throws(() => indentedBlock("root:\n  value: true", "missing", 0), /missing missing block/);
});

test("fuzz workflow runs every harness with bounded scheduled coverage", () => {
  const workflow = readWorkflow(".github/workflows/fuzz-smoke.yml");
  const fuzzManifest = readFileSync("fuzz/Cargo.toml", "utf8");
  const manifestTargets = Array.from(
    fuzzManifest.matchAll(/^\[\[bin\]\]\nname = "([^"]+)"$/gm),
    (match) => match[1],
  );
  const pushPaths = listedPaths(indentedBlock(workflow, "push", 2));
  const job = indentedBlock(workflow, "fuzz-smoke", 2);
  const workflowTargets = job
    .match(/targets=\(([^)]+)\)/)?.[1]
    .trim()
    .split(/\s+/);

  assert.notEqual(manifestTargets.length, 0, "fuzz manifest must define targets");
  assert.deepEqual(workflowTargets, manifestTargets);
  assert.match(workflow, /^  schedule:\n    - cron: '30 5 \* \* 0'$/m);
  assert.doesNotMatch(workflow, /^  pull_request:/m, "fuzz runs on main, not on pull requests");
  assert.match(workflow, /FUZZ_TIME_SECONDS:.*'schedule'.*'300'.*'30'/);
  assert.match(workflow, /FUZZ_TARGET_TRIPLE: x86_64-unknown-linux-gnu/);
  assert.match(job, /persist-credentials: false/);
  assert.match(job, /toolchain: nightly-2026-07-20/);
  assert.match(job, /tool: cargo-fuzz@0\.13\.2/);
  assert.match(job, /fallback: cargo-install/);
  assert.match(job, /cargo \+nightly-2026-07-20 metadata --locked/);
  assert.match(job, /set -u/);
  assert.match(job, /for target in "\$\{targets\[@\]\}"/);
  assert.match(
    job,
    /cargo \+nightly-2026-07-20 fuzz run --target "\$FUZZ_TARGET_TRIPLE" "\$target"/,
  );
  assert.match(job, /-max_total_time="\$FUZZ_TIME_SECONDS" -timeout=10/);
  assert.match(job, /-dict="\$PWD\/fuzz\/dicts\/\$\{target\}\.dict"/);
  assert.match(job, /if ! cargo[\s\S]*failed=1[\s\S]*exit "\$failed"/);
  assert.match(job, /actions\/upload-artifact@cf430e030ddbb5b0abf93d22962f4752f3646cd9/);
  assert.match(job, /if: failure\(\)[\s\S]*path: fuzz\/artifacts\//);

  for (const path of [
    "fuzz/**",
    "Cargo.toml",
    "Cargo.lock",
    ".cargo/**",
    "crates/extract/**",
    "crates/core/**",
    "crates/types/**",
    "crates/io/**",
    "crates/graph/**",
    "crates/config/**",
    "crates/security/**",
    "crates/engine/src/codeowners.rs",
    "rust-toolchain.toml",
    ".github/workflows/fuzz-smoke.yml",
  ]) {
    assert.ok(pushPaths.includes(path), `fuzz push filter is missing ${path}`);
  }
});

test("fuzz job time limit covers the fuzz time of every target for each event", () => {
  const workflow = readWorkflow(".github/workflows/fuzz-smoke.yml");
  const job = indentedBlock(workflow, "fuzz-smoke", 2);
  const targetCount = job
    .match(/targets=\(([^)]+)\)/)[1]
    .trim()
    .split(/\s+/).length;
  const fuzzSeconds = workflow.match(
    /FUZZ_TIME_SECONDS: \$\{\{ github\.event_name == 'schedule' && '(\d+)' \|\| '(\d+)' \}\}/,
  );
  assert.ok(fuzzSeconds, "FUZZ_TIME_SECONDS must select a scheduled and a default value");
  const timeout = job.match(
    /^ {4}timeout-minutes: \$\{\{ github\.event_name == 'schedule' && (\d+) \|\| (\d+) \}\}$/m,
  );
  assert.ok(timeout, "timeout-minutes must select a scheduled and a default value");
  // A push run on main spends about 12 minutes on the toolchain, the cache
  // and the target builds before and between the fuzz runs. The check
  // reserves 20 minutes to keep a margin for a slow runner or a cold cache.
  const overheadSeconds = 20 * 60;
  for (const [event, index] of [
    ["schedule", 1],
    ["push", 2],
  ]) {
    const neededSeconds = targetCount * Number(fuzzSeconds[index]) + overheadSeconds;
    assert.ok(
      Number(timeout[index]) * 60 >= neededSeconds,
      `${event} run needs ${neededSeconds}s but the job limit is ${timeout[index]} minutes`,
    );
  }
});

test("branch coverage reports weekly on the Fuzz Smoke nightly without gating releases", async () => {
  const workflow = readWorkflow(".github/workflows/branch-coverage.yml");
  const fuzzJob = indentedBlock(readWorkflow(".github/workflows/fuzz-smoke.yml"), "fuzz-smoke", 2);
  const triggers = indentedBlock(workflow, "on", 0);
  const job = indentedBlock(workflow, "branch-coverage", 2);
  const { REQUIRED_WORKFLOWS } = await import("./verify-release-ci.mjs");
  const fuzzNightly = fuzzJob.match(/toolchain: (nightly-\d{4}-\d{2}-\d{2})/)?.[1];

  assert.ok(fuzzNightly, "Fuzz Smoke must pin a dated nightly");
  assert.match(workflow, new RegExp(`^  NIGHTLY_TOOLCHAIN: ${fuzzNightly}$`, "m"));
  assert.match(triggers, /^  schedule:\n    - cron: '20 4 \* \* 1'$/m);
  assert.match(triggers, /^  workflow_dispatch:$/m);
  assert.doesNotMatch(triggers, /^  (push|pull_request|pull_request_target):/m);
  assert.ok(
    !REQUIRED_WORKFLOWS.some(({ file }) => file === "branch-coverage.yml"),
    "a report-only scheduled workflow must not gate releases",
  );
  assert.match(workflow, /^permissions: \{\}$/m);
  assert.match(job, /permissions:\n      contents: read/);
  assert.match(job, /persist-credentials: false/);
  assert.match(job, /toolchain: \$\{\{ env\.NIGHTLY_TOOLCHAIN \}\}/);
  assert.match(
    job,
    /cargo \+"\$NIGHTLY_TOOLCHAIN" llvm-cov --no-clean --workspace --branch --lcov/,
  );
  assert.match(job, /\/\^BRF:\/[\s\S]*\/\^BRH:\/[\s\S]*GITHUB_STEP_SUMMARY/);
  assert.doesNotMatch(job, /exit 1|FLOOR=/, "branch coverage only reports and has no floor");
});

test("the oracle seeds workflow runs the wide seed range on a schedule, outside pull request CI", async () => {
  const workflow = readWorkflow(".github/workflows/oracle-seeds.yml");
  const sequences = readFileSync(
    "crates/engine/tests/integration/cache_model/sequences.rs",
    "utf8",
  );
  const triggers = indentedBlock(workflow, "on", 0);
  const job = indentedBlock(workflow, "cache-model-seeds", 2);
  const { REQUIRED_WORKFLOWS } = await import("./verify-release-ci.mjs");

  assert.match(triggers, /^  schedule:\n    - cron: '40 2 \* \* \*'$/m);
  assert.match(triggers, /^  workflow_dispatch:$/m);
  assert.doesNotMatch(triggers, /^  (push|pull_request|pull_request_target):/m);
  assert.ok(
    !REQUIRED_WORKFLOWS.some(({ file }) => file === "oracle-seeds.yml"),
    "a scheduled seed run must not gate releases",
  );
  assert.match(workflow, /^permissions: \{\}$/m);
  assert.match(job, /permissions:\n      contents: read/);
  assert.match(job, /persist-credentials: false/);
  assert.match(sequences, /#\[ignore = [^\]]*\]\nfn seed_sweep_matches_cache_free_runs\(\)/);
  assert.match(sequences, /"FALLOW_CACHE_MODEL_SEEDS"/);
  assert.match(sequences, /"FALLOW_CACHE_MODEL_SEED_START"/);
  assert.match(
    job,
    /cache_model::sequences::seed_sweep_matches_cache_free_runs[\s\S]*-- --ignored --exact/,
  );
  assert.match(job, /export FALLOW_CACHE_MODEL_SEEDS=/);
  assert.match(job, /export FALLOW_CACHE_MODEL_SEED_START=/);
  assert.match(
    job,
    /panicked at[\s\S]*GITHUB_STEP_SUMMARY/,
    "a failure prints the failing sequence",
  );
  assert.match(job, /exit "\$status"/);
  assert.doesNotMatch(
    readWorkflow(".github/workflows/ci.yml"),
    /seed_sweep_matches_cache_free_runs|FALLOW_CACHE_MODEL_SEEDS/,
    "pull request CI keeps the fixed seeds",
  );
});

test("the oracle seeds workflow runs the mutation result cache seeds with the real runners", () => {
  const workflow = readWorkflow(".github/workflows/oracle-seeds.yml");
  const sequences = readFileSync(
    "crates/mutation-runner/src/mutation/cache_model/sequences.rs",
    "utf8",
  );
  const job = indentedBlock(workflow, "mutation-cache-model-seeds", 2);

  assert.match(job, /permissions:\n      contents: read/);
  assert.match(job, /persist-credentials: false/);
  assert.match(job, /actions\/setup-node@/);
  assert.match(job, /oven-sh\/setup-bun@/);
  assert.match(job, /npm ci --prefix tools\/mutation-runner/);
  assert.match(job, /FALLOW_MUTATION_E2E_REQUIRED: '1'/, "a missing runner fails the run");
  assert.match(sequences, /#\[ignore = [^\]]*\]\nfn seed_sweep_matches_cache_free_runs\(\)/);
  assert.match(sequences, /"FALLOW_MUTATION_CACHE_MODEL_SEEDS"/);
  assert.match(sequences, /"FALLOW_MUTATION_CACHE_MODEL_SEED_START"/);
  assert.match(
    job,
    /mutation::cache_model::sequences::seed_sweep_matches_cache_free_runs[\s\S]*-- --ignored --exact/,
  );
  assert.match(job, /export FALLOW_MUTATION_CACHE_MODEL_SEEDS=/);
  assert.match(job, /export FALLOW_MUTATION_CACHE_MODEL_SEED_START=/);
  assert.match(
    job,
    /panicked at[\s\S]*GITHUB_STEP_SUMMARY/,
    "a failure prints the failing sequence",
  );
  assert.match(job, /exit "\$status"/);
  assert.doesNotMatch(
    readWorkflow(".github/workflows/ci.yml"),
    /FALLOW_MUTATION_CACHE_MODEL_SEEDS/,
    "pull request CI keeps the fixed seeds",
  );
});

test("the oracle seeds workflow runs the reach selection differential seeds", () => {
  const workflow = readWorkflow(".github/workflows/oracle-seeds.yml");
  const oracle = readFileSync(
    "crates/mutation-runner/src/mutation/cache_model/reach_differential.rs",
    "utf8",
  );
  const job = indentedBlock(workflow, "mutation-cache-model-seeds", 2);
  const step = job.slice(
    job.indexOf("Run the wide seed range of the reach selection differential"),
  );

  assert.match(
    step,
    /if: \$\{\{ !cancelled\(\) \}\}/,
    "a failure of the cache model seeds does not hide this run",
  );
  assert.match(step, /FALLOW_MUTATION_E2E_REQUIRED: '1'/, "a missing runner fails the run");
  assert.match(oracle, /#\[ignore = [^\]]*\]\nfn reach_seed_sweep\(\)/);
  assert.match(oracle, /"FALLOW_MUTATION_REACH_MODEL_SEEDS"/);
  assert.match(oracle, /"FALLOW_MUTATION_REACH_MODEL_SEED_START"/);
  assert.match(
    oracle,
    /seeds failed:/,
    "the summary excerpt starts at the list of each failing seed",
  );
  assert.match(
    step,
    /mutation::cache_model::reach_differential::reach_seed_sweep[\s\S]*-- --ignored --exact/,
  );
  assert.match(step, /export FALLOW_MUTATION_REACH_MODEL_SEEDS=/);
  assert.match(step, /export FALLOW_MUTATION_REACH_MODEL_SEED_START=/);
  assert.match(
    step,
    /seeds failed:[\s\S]*GITHUB_STEP_SUMMARY/,
    "a failure prints each failing seed",
  );
  assert.match(step, /exit "\$status"/);
  assert.doesNotMatch(
    readWorkflow(".github/workflows/ci.yml"),
    /reach_seed_sweep|FALLOW_MUTATION_REACH_MODEL_SEEDS/,
    "pull request CI keeps the fixed seeds",
  );
});

test("the oracle seeds workflow runs the permutation oracle seeds", () => {
  const workflow = readWorkflow(".github/workflows/oracle-seeds.yml");
  const oracle = readFileSync("crates/cli/tests/integration/permutation/oracle.rs", "utf8");
  const job = indentedBlock(workflow, "permutation-seeds", 2);

  assert.match(job, /permissions:\n      contents: read/);
  assert.match(job, /persist-credentials: false/);
  assert.match(oracle, /#\[ignore = [^\]]*\]\nfn seed_sweep_keeps_output_identical\(\)/);
  assert.match(oracle, /"FALLOW_PERMUTATION_SEEDS"/);
  assert.match(oracle, /"FALLOW_PERMUTATION_SEED_START"/);
  assert.match(
    job,
    /permutation::oracle::seed_sweep_keeps_output_identical[\s\S]*-- --ignored --exact/,
  );
  assert.match(job, /export FALLOW_PERMUTATION_SEEDS=/);
  assert.match(job, /export FALLOW_PERMUTATION_SEED_START=/);
  const failureText = "the output changes with the discovery order";
  assert.ok(oracle.includes(failureText), "the oracle panics with the text that the job finds");
  assert.ok(job.includes(`grep -q '${failureText}'`), "the job finds the panic text of the oracle");
  assert.match(job, /panicked at[\s\S]*GITHUB_STEP_SUMMARY/, "a failure prints the failing seeds");
  assert.match(job, /exit "\$status"/);
  assert.doesNotMatch(
    readWorkflow(".github/workflows/ci.yml"),
    /FALLOW_PERMUTATION_SEEDS|seed_sweep_keeps_output_identical/,
    "pull request CI keeps the fixed seeds",
  );
});

test("the oracle seeds workflow runs the surface differential seeds with the Node bindings", () => {
  const workflow = readWorkflow(".github/workflows/oracle-seeds.yml");
  const oracle = readFileSync(
    "crates/mcp/tests/integration/surface_differential/oracle.rs",
    "utf8",
  );
  const surfaces = readFileSync(
    "crates/mcp/tests/integration/surface_differential/surfaces.rs",
    "utf8",
  );
  const job = indentedBlock(workflow, "surface-differential-seeds", 2);

  assert.match(job, /permissions:\n      contents: read/);
  assert.match(job, /persist-credentials: false/);
  assert.match(oracle, /#\[ignore = [^\]]*\]\nfn seed_sweep_agrees_on_every_surface\(\)/);
  assert.match(oracle, /"FALLOW_SURFACE_SEEDS"/);
  assert.match(oracle, /"FALLOW_SURFACE_SEED_START"/);
  assert.match(surfaces, /NODE_ADDON_ENV: &str = "FALLOW_SURFACE_NODE_ADDON"/);
  assert.match(job, /npx napi build --platform --no-js/);
  assert.match(job, /export FALLOW_SURFACE_NODE_ADDON=/);
  assert.match(job, /export FALLOW_SURFACE_SEEDS=/);
  assert.match(job, /export FALLOW_SURFACE_SEED_START=/);
  assert.match(job, /surface_differential:: \\\n\s+-- --include-ignored/);
  const failureText = "the surfaces disagree";
  assert.ok(oracle.includes(failureText), "the oracle panics with the text that the job finds");
  assert.ok(job.includes(`grep -q '${failureText}'`), "the job finds the panic text of the oracle");
  assert.match(job, /panicked at[\s\S]*GITHUB_STEP_SUMMARY/, "a failure prints the failing seed");
  assert.match(job, /exit "\$status"/);
  assert.match(job, /npm ci --prefix tools\/type-aware-sidecar/);
  const ci = readWorkflow(".github/workflows/ci.yml");
  assert.doesNotMatch(ci, /FALLOW_SURFACE_SEEDS|seed_sweep_agrees_on_every_surface/);
  assert.doesNotMatch(indentedBlock(ci, "check", 2), /FALLOW_SURFACE_NODE_ADDON/);
  const napi = indentedBlock(ci, "napi", 2);
  assert.match(napi, /npm ci --prefix tools\/type-aware-sidecar/);
  assert.match(
    napi,
    /export FALLOW_SURFACE_NODE_ADDON=.*\n\s+cargo test .*surface_differential::reports::/,
  );
});

test("the oracle seeds workflow runs the Unicode span tests with a wide case range", () => {
  const workflow = readWorkflow(".github/workflows/oracle-seeds.yml");
  const job = indentedBlock(workflow, "unicode-span-seeds", 2);

  assert.match(job, /permissions:\n      contents: read/);
  assert.match(job, /persist-credentials: false/);
  assert.match(job, /--lib unicode_span_oracle/);
  assert.match(job, /export PROPTEST_CASES=/);
  assert.match(job, /export PROPTEST_RNG_SEED=/);
  assert.match(job, /minimal failing input[\s\S]*GITHUB_STEP_SUMMARY/, "a failure prints the case");
  assert.match(job, /exit "\$status"/);
  assert.doesNotMatch(
    readWorkflow(".github/workflows/ci.yml"),
    /PROPTEST_RNG_SEED|PROPTEST_CASES/,
    "pull request CI keeps the fixed seed and the default case count",
  );
});

test("the oracle seeds workflow runs the platform oracle seeds outside pull request CI", () => {
  const workflow = readWorkflow(".github/workflows/oracle-seeds.yml");
  const oracle = readFileSync("crates/cli/tests/integration/platform/oracle.rs", "utf8");
  const job = indentedBlock(workflow, "platform-seeds", 2);

  assert.match(job, /permissions:\n      contents: read/);
  assert.match(job, /persist-credentials: false/);
  assert.match(oracle, /#\[ignore = [^\]]*\]\nfn seed_sweep_keeps_findings_identical\(\)/);
  assert.match(oracle, /"FALLOW_PLATFORM_SEEDS"/);
  assert.match(oracle, /"FALLOW_PLATFORM_SEED_START"/);
  assert.match(
    job,
    /platform::oracle::seed_sweep_keeps_findings_identical[\s\S]*-- --ignored --exact/,
  );
  assert.match(job, /export FALLOW_PLATFORM_SEEDS=/);
  assert.match(job, /export FALLOW_PLATFORM_SEED_START=/);
  assert.match(
    job,
    /panicked at[\s\S]*GITHUB_STEP_SUMMARY/,
    "a failure prints the failing project seed and form",
  );
  assert.match(job, /exit "\$status"/);
  assert.doesNotMatch(
    readWorkflow(".github/workflows/ci.yml"),
    /seed_sweep_keeps_findings_identical|FALLOW_PLATFORM_SEEDS/,
    "pull request CI keeps the fixed seeds",
  );
});

test("public skill drift only warns in CI, and a check that cannot run fails", () => {
  const workflow = readWorkflow(".github/workflows/ci.yml");
  const job = indentedBlock(workflow, "skills-vendor", 2);
  const lintJob = indentedBlock(workflow, "check-lint", 2);
  const jsJob = indentedBlock(workflow, "js-lint", 2);
  const aggregate = indentedBlock(workflow, "ci-ok", 2);
  const rustPaths = listedPaths(indentedBlock(workflow, "rust", 12));

  assert.deepEqual(
    job.match(/^ +if: .*$/gmu),
    [
      "    if: needs.changes.outputs.skills == 'true' || (github.event_name == 'push' && needs.changes.outputs.main-full != 'false')",
    ],
    "the job and each step run on pull requests and on pushes",
  );
  assert.equal(job.match(/^ +(?:- )?run:/gmu).length, 1, "no other step can fail the job on drift");
  assert.doesNotMatch(job, /working-directory:/u, "the check reads the checked-out commit");
  const script = stepScript(job, "Check public skill matches the Fallow source contract");
  const dir = mkdtempSync(join(tmpdir(), "skills-contract-"));
  try {
    for (const [output, checkStatus, jobStatus, annotations, summary] of [
      ["matches", 0, 0, [], /^$/u],
      [
        "result: drift",
        1,
        0,
        ["warning"],
        /: drift\n[\s\S]*Release Validation fails[\s\S]*sync-skills-companion/u,
      ],
      ["SKILL.md source is missing YAML frontmatter", 2, 2, ["error"], /: failed\n[\s\S]*exit 2/u],
      ["public skill contract drift\nFATAL", 1, 1, ["error"], /: failed\n[\s\S]*exit 1/u],
    ]) {
      const summaryFile = join(dir, "summary");
      writeFileSync(summaryFile, "");
      const node = `node() { echo "node $*"; echo 'vendor-skills: ${output}' >&2; return ${checkStatus}; }`;
      const run = runProcess("bash", ["-e", "-c", `${node}\n${script}`], {
        encoding: "utf8",
        env: { ...process.env, GITHUB_STEP_SUMMARY: summaryFile, RUNNER_TEMP: dir },
      });
      assert.equal(run.status, jobStatus, `${output}: ${run.stderr}`);
      assert.match(run.stdout, /^node scripts\/vendor-skills\.mjs --check$/mu, output);
      const shown = [...run.stdout.matchAll(/^::(\w+) title=Public skills contract::/gmu)];
      assert.deepEqual(
        shown.map(([, kind]) => kind),
        annotations,
        output,
      );
      assert.match(readFileSync(summaryFile, "utf8"), summary, output);
    }
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
  assert.match(job, /FALLOW_SKILLS_DIR: \$\{\{ github\.workspace \}\}\/\.fallow-skills-src/u);
  assert.doesNotMatch(job, /continue-on-error: true|contents: write|id-token: write/u);
  assert.match(aggregate, /needs: \[[^\n]*skills-vendor/u);
  assert.ok(rustPaths.includes("npm/fallow/skills/fallow/**"));
  assert.ok(rustPaths.includes("npm/fallow/skills/fallow-setup/**"));
  assert.match(lintJob, /run: CI=true npm run generate:contracts:check/u);
  assert.match(jsJob, /run: npm run check:agent-adapters/u);
});

test("release validation fails when the public companion skill differs", () => {
  const job = indentedBlock(
    readWorkflow(".github/workflows/release-validation.yml"),
    "skills-contract",
    2,
  );
  assert.match(job, /permissions:\n\s+contents: read/u);
  assert.match(job, /repository: fallow-rs\/fallow-skills\n\s+path: \.fallow-skills-src/u);
  assert.match(job, /FALLOW_SKILLS_DIR: \$\{\{ github\.workspace \}\}\/\.fallow-skills-src/u);
  assert.match(job, /run: node scripts\/vendor-skills\.mjs --check$/mu);
  assert.doesNotMatch(job, /continue-on-error|contents: write|id-token: write|secrets\./u);
});

test("the docs parity steps check the contracts of the checked-out commit", () => {
  const steps = workflowSteps(
    indentedBlock(readWorkflow(".github/workflows/ci.yml"), "js-lint", 2),
  );
  for (const [name, command] of [
    [
      "Cross-repository telemetry documentation parity",
      "python3 scripts/check_telemetry_doc_sync.py",
    ],
    ["Audit schema documentation parity", "node scripts/check-audit-schema-doc-sync.mjs"],
  ]) {
    const step = steps.find((text) => text.startsWith(`name: ${name}\n`));
    assert.ok(step, `missing step ${name}`);
    assert.ok(step.includes(`run: ${command}\n`), `${name} runs ${command}`);
    assert.doesNotMatch(step, /working-directory:|^ +if:/mu, `${name} runs from the root`);
  }
});

/** The `run: |` script of the step `name` in `job`, without its indent. */
const stepScript = (job, name) => {
  const step = job.match(
    new RegExp(
      `- name: ${name}\\n[\\s\\S]*?run: \\|\\n([\\s\\S]*?)(?=\\n\\s+- (?:name|uses): |$)`,
      "u",
    ),
  );
  assert.ok(step, `missing step ${name}`);
  return step[1].replace(/^ {10}/gmu, "");
};

test("the skills companion sync opens the companion pull request after a skill merge", () => {
  const workflow = readWorkflow(".github/workflows/skills-companion-sync.yml");
  const triggers = indentedBlock(workflow, "on", 0);
  const prepare = indentedBlock(workflow, "prepare", 2);
  const publish = indentedBlock(workflow, "publish", 2);
  const step = (job, name) => {
    const text = workflowSteps(job).find((candidate) => candidate.startsWith(`name: ${name}\n`));
    assert.ok(text, `missing step ${name}`);
    return text;
  };

  assert.match(triggers, /^  push:\n    branches: \[main\]\n    paths:\n/mu);
  assert.deepEqual(
    Array.from(indentedBlock(triggers, "  push", 0).matchAll(/^ {6}- (.+)$/gmu), (m) => m[1]),
    [
      "npm/fallow/skills/**",
      "scripts/released-skills.mjs",
      "scripts/sync-skills-companion.mjs",
      "scripts/vendor-skills.mjs",
      ".github/workflows/skills-companion-sync.yml",
    ],
  );
  assert.doesNotMatch(triggers, /pull_request/u, "only a merged pin can be published");
  assert.match(workflow, /^permissions: \{\}$/mu);
  assert.match(
    workflow,
    /skills-companion-release-sync[\s\S]*skills-companion-sync-\{0\}[\s\S]*cancel-in-progress: false/mu,
  );
  assert.match(workflow, /^  SYNC_BRANCH: sync-fallow-skills$/mu);
  assert.match(workflow, /^  RELEASE_SYNC_BRANCH: sync-fallow-release$/mu);
  assert.match(triggers, /^  workflow_call:/mu);
  assert.deepEqual(
    Array.from(indentedBlock(workflow, "jobs", 0).matchAll(/^ {2}([\w-]+):$/gmu), (m) => m[1]),
    ["prepare", "publish"],
  );
  for (const job of [prepare, publish]) {
    assert.match(job, /^ {4}permissions:\n {6}contents: read\n/mu);
    assert.doesNotMatch(job, /^ {4}env:/mu);
    assert.doesNotMatch(job, /GITHUB_ENV|GITHUB_PATH/u);
    for (const uses of job.matchAll(/uses: ([^\s]+)/gu)) {
      assert.match(uses[1], /@[0-9a-f]{40}$/u, `${uses[1]} must be pinned by SHA`);
    }
    assert.equal(
      job.match(/persist-credentials: false/gu)?.length,
      job.match(/uses: actions\/checkout@/gu)?.length,
    );
  }
  assert.doesNotMatch(indentedBlock(workflow, "env", 0), /secrets\.|steps\./u);
  assert.match(
    prepare,
    /if: github\.repository == 'fallow-rs\/fallow' && \(github\.ref == 'refs\/heads\/main' \|\| github\.event_name == 'release'\)/u,
  );

  const credential = step(prepare, "Select the cross-repository credential");
  assert.match(credential, /\n {10}APP_CLIENT_ID: \$\{\{ vars\.SKILLS_SYNC_APP_CLIENT_ID \}\}\n/u);
  assert.match(
    credential,
    /\n {10}HAS_APP_KEY: \$\{\{ secrets\.SKILLS_SYNC_APP_PRIVATE_KEY != '' \}\}\n/u,
  );
  assert.match(credential, /\n {10}HAS_TOKEN: \$\{\{ secrets\.SKILLS_SYNC_TOKEN != '' \}\}\n/u);

  // The prepare job runs companion code, so it may only test that a secret is set.
  assert.equal(
    prepare.match(/secrets\.[A-Z_]+/gu)?.join(","),
    "secrets.SKILLS_SYNC_APP_PRIVATE_KEY,secrets.SKILLS_SYNC_TOKEN",
  );
  assert.doesNotMatch(prepare, /GH_TOKEN|create-github-app-token/u);
  assert.match(
    step(prepare, "Prepare the companion commit"),
    /sync_args=\(--pin "\$target_pin" --no-gpg-sign\)[\s\S]*sync-skills-companion\.mjs "\$\{sync_args\[@\]\}"[\s\S]*bundle create "\$RUNNER_TEMP\/sync\.bundle" HEAD "\^\$before"/u,
  );

  // The publish job runs no repository code: no setup action, no node, python or npm.
  assert.match(publish, /^ {4}needs: prepare$/mu);
  assert.doesNotMatch(publish, /setup-node|setup-python|\bnode |\bpython3? |\bnpm |\bnpx /u);
  const app = step(publish, "Create the GitHub App token");
  assert.match(app, /client-id: \$\{\{ vars\.SKILLS_SYNC_APP_CLIENT_ID \}\}\n/u);
  assert.match(app, /private-key: \$\{\{ secrets\.SKILLS_SYNC_APP_PRIVATE_KEY \}\}\n/u);
  assert.match(app, /repositories: fallow-skills\n/u);
  assert.match(app, /permission-contents: write\n\s+permission-pull-requests: write\s*$/u);
  assert.doesNotMatch(app, /permission-workflows/u);

  const open = step(publish, "Open or update the sync pull request");
  assert.match(
    open,
    /GH_TOKEN: \$\{\{ steps\.app\.outputs\.token \|\| secrets\.SKILLS_SYNC_TOKEN \}\}/u,
  );
  assert.match(
    open,
    /if \[ "\$COMMITTED" != "true" \]; then[\s\S]*?gh pr close[\s\S]*?exit 0\n {10}fi/u,
  );
  assert.match(
    open,
    /safe_git\(\) \{ git -C companion -c core\.hooksPath=\/dev\/null -c core\.fsmonitor=false "\$@"; \}/u,
  );
  assert.doesNotMatch(
    open.replace(/safe_git\(\) \{[^\n]*\}/u, ""),
    /(^|[\s;(])git /mu,
    "every git call goes through safe_git",
  );
  assert.match(open, /"\$\(safe_git rev-parse HEAD\)" != "\$BASE"/u);
  assert.match(open, /"\$\(safe_git rev-parse FETCH_HEAD\)" != "\$COMMIT"/u);
  assert.match(open, /"\$\(safe_git rev-parse FETCH_HEAD~1\)" != "\$BASE"/u);
  assert.match(open, /commit --quiet --amend --reset-author --no-gpg-sign -s/u);
  assert.match(open, /push --force --quiet "https:\/\/github\.com\/\$COMPANION_REPOSITORY\.git"/u);
  assert.doesNotMatch(open, /x-access-token:\$\{?GH_TOKEN\}?@/u, "no token in a remote URL");
});

test("the skills companion sync passes with a notice when no credential is set", () => {
  const workflow = readWorkflow(".github/workflows/skills-companion-sync.yml");
  const prepare = indentedBlock(workflow, "prepare", 2);
  const script = stepScript(prepare, "Select the cross-repository credential");
  const dir = mkdtempSync(join(tmpdir(), "skills-sync-credential-"));
  try {
    const select = (env) => {
      const output = join(dir, "output");
      writeFileSync(output, "");
      const result = runProcess("bash", ["-e", "-c", script], {
        encoding: "utf8",
        env: {
          PATH: process.env.PATH,
          GITHUB_OUTPUT: output,
          GITHUB_SHA: "a".repeat(40),
          COMPANION_REPOSITORY: "fallow-rs/fallow-skills",
          APP_CLIENT_ID: "",
          HAS_APP_KEY: "false",
          HAS_TOKEN: "false",
          ...env,
        },
      });
      assert.equal(result.status, 0, result.stderr);
      return { mode: readFileSync(output, "utf8").trim(), stdout: result.stdout };
    };

    const none = select({});
    assert.equal(none.mode, "mode=none");
    assert.match(
      none.stdout,
      /^::notice [^\n]*SKILLS_SYNC_APP_PRIVATE_KEY[^\n]*SKILLS_SYNC_TOKEN/mu,
    );
    assert.equal(select({ APP_CLIENT_ID: "Iv1.x", HAS_APP_KEY: "true" }).mode, "mode=app");
    assert.equal(
      select({ APP_CLIENT_ID: "Iv1.x", HAS_APP_KEY: "true", HAS_TOKEN: "true" }).mode,
      "mode=app",
    );
    assert.equal(select({ HAS_TOKEN: "true" }).mode, "mode=token");
    assert.equal(select({ APP_CLIENT_ID: "Iv1.x", HAS_TOKEN: "true" }).mode, "mode=token");
    assert.equal(select({ APP_CLIENT_ID: "Iv1.x" }).mode, "mode=none");
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }

  // Without a credential every later prepare step skips, and the publish job skips.
  for (const text of workflowSteps(prepare).slice(1)) {
    assert.match(
      text,
      /\n {8}if: steps\.(?:credential\.outputs\.mode != 'none'|sync\.outputs\.committed == 'true')\n/u,
      text.split("\n")[0],
    );
  }
  assert.match(
    indentedBlock(workflow, "publish", 2),
    /^ {4}if: needs\.prepare\.outputs\.mode != 'none' && needs\.prepare\.outputs\.mode != ''$/mu,
  );
});

test("bundled skill validation uses the root lockfile without network fallback", () => {
  const workflow = readWorkflow(".github/workflows/ci.yml");
  const npmPackageJob = indentedBlock(workflow, "npm-package", 2);
  const rootPackage = JSON.parse(readFileSync("package.json", "utf8"));
  const nestedPackage = JSON.parse(readFileSync("npm/fallow/package.json", "utf8"));
  const lockfile = readFileSync("pnpm-lock.yaml", "utf8");

  assert.equal(rootPackage.devDependencies["@tanstack/intent"], "0.5.7");
  assert.equal(
    nestedPackage.devDependencies?.["@tanstack/intent"],
    rootPackage.devDependencies["@tanstack/intent"],
  );
  assert.match(
    lockfile,
    /^ {6}'@tanstack\/intent':\n {8}specifier: 0\.5\.7\n {8}version: 0\.5\.7$/mu,
  );
  assert.match(lockfile, /^ {2}'@tanstack\/intent@0\.5\.7':$/mu);
  assert.match(
    npmPackageJob,
    /pnpm install --frozen-lockfile --ignore-scripts[\s\S]*npx --no-install intent validate npm\/fallow\/skills/,
  );
  assert.doesNotMatch(npmPackageJob, /npx[^\n]*@tanstack\/intent@/);
});

test("CI runs the checked-in Action against the current Rust binary", () => {
  const workflow = readWorkflow(".github/workflows/ci.yml");
  const changesJob = indentedBlock(workflow, "changes", 2);
  const actionFilter = listedPaths(indentedBlock(changesJob, "action-current", 12));
  const actionJob = indentedBlock(workflow, "action-current", 2);
  const aggregateJob = indentedBlock(workflow, "ci-ok", 2);

  assert.match(actionJob, /needs: changes/);
  assert.match(actionJob, /if: needs\.changes\.outputs\.action-current == 'true'/);
  assert.match(actionJob, /timeout-minutes: (?:1[0-9]|20)/);
  assert.match(actionJob, /persist-credentials: false/);
  assert.match(actionJob, /uses: \.\/\.github\/actions\/setup-rust/);
  assert.match(actionJob, /cargo build --bin fallow/);
  assert.match(
    actionJob,
    /FALLOW_BIN: \$\{\{ github\.workspace \}\}\/target\/debug\/fallow[\s\S]*bash action\/tests\/run\.sh/,
  );
  assert.match(actionJob, /uses: \.\//);
  assert.match(actionJob, /FALLOW_INSTALL_DRY_RUN: "true"/);
  assert.match(actionJob, /format: json/);
  assert.match(actionJob, /jq empty "\$RESULTS_PATH"/);
  assert.match(aggregateJob, /action-current/);

  for (const path of [
    "action/**",
    "action.yml",
    "crates/**",
    "Cargo.toml",
    "Cargo.lock",
    ".github/actions/setup-rust/**",
    ".github/workflows/ci.yml",
    "scripts/workflow-policy.test.mjs",
  ]) {
    assert.ok(actionFilter.includes(path), `current-binary Action filter is missing ${path}`);
  }
});

test("Action smoke tests select the candidate only for v4 before cutover or the v4 branch", (t) => {
  const workflow = readWorkflow(".github/workflows/test-action.yml");
  const job = indentedBlock(workflow, "test-action-scripts", 2);
  const script = stepScript(job, "Select the CLI");
  const cwd = mkdtempSync(join(tmpdir(), "action-candidate-"));
  t.after(() => rmSync(cwd, { recursive: true, force: true }));
  mkdirSync(join(cwd, "action/scripts"), { recursive: true });
  for (const file of ["action/scripts/install.sh", "action/scripts/workflow-command.sh"]) {
    copyFileSync(file, join(cwd, file));
  }
  const output = join(cwd, "output");
  for (const [head, version, request, expected] of [
    ["fix/example", "3.59.1", "", true],
    ["", "3.59.1", "4.*", true],
    ["fix/example", "3.59.1", "^4", true],
    ["fix/example", "3.59.1", "^3", false],
    ["fix/example", "4.0.0", "", false],
    ["fix/example", "4.1.0", "^4", false],
    ["v4", "4.0.0", "^4", true],
  ]) {
    writeFileSync(join(cwd, "Cargo.toml"), `[workspace.package]\nversion = "${version}"\n`);
    writeFileSync(
      join(cwd, "action.yml"),
      request ? `inputs:\n  version:\n    default: '${request}'\n` : readWorkflow("action.yml"),
    );
    writeFileSync(output, "");
    const result = runProcess("bash", ["-e", "-c", script], {
      cwd,
      env: { ...process.env, GITHUB_HEAD_REF: head, GITHUB_OUTPUT: output },
      encoding: "utf8",
    });
    assert.equal(result.status, 0, result.stderr);
    assert.equal(
      readFileSync(output, "utf8").trim(),
      `use-candidate=${expected}`,
      `${head} ${version} ${request}`,
    );
  }
});

test("Action smoke jobs use npm unless the producer selects the candidate", () => {
  const workflow = readWorkflow(".github/workflows/test-action.yml");
  const { "test-action-scripts": producer, ...consumers } = workflowJobs(workflow);
  assert.match(producer, /id: candidate-mode\n/u);
  assert.match(
    producer,
    /use-candidate: \$\{\{ steps\.candidate-mode\.outputs\.use-candidate \}\}/u,
  );
  const steps = workflowSteps(producer);
  for (const token of ["setup-rust", "cargo build --bin fallow", "actions/upload-artifact@"]) {
    const step = steps.find((text) => text.includes(token));
    assert.ok(step, token);
    assert.match(step, /^ +if: steps\.candidate-mode\.outputs\.use-candidate == 'true'$/mu);
  }
  assert.match(producer, /name: fallow-cli\n +path: target\/debug\/fallow/u);
  assert.match(
    workflow,
    /&download-cli\n +uses: actions\/download-artifact@.*\n +if: needs\.test-action-scripts\.outputs\.use-candidate == 'true'\n +with:\n +name: fallow-cli/u,
  );
  assert.match(
    workflow,
    /&use-cli\n +name: .*\n +if: needs\.test-action-scripts\.outputs\.use-candidate == 'true'\n +run: \|\n[^]*?FALLOW_INSTALL_DRY_RUN=true/u,
  );
  assert.doesNotMatch(workflow, /^ +FALLOW_INSTALL_DRY_RUN:/mu);
  assert.equal(workflow.match(/FALLOW_INSTALL_DRY_RUN=/gu)?.length, 1);
  assert.ok(Object.keys(consumers).length > 0);
  assert.doesNotMatch(workflow, /^    if: .*use-candidate/mu);
  for (const [name, job] of Object.entries(consumers)) {
    assert.match(job, /needs: test-action-scripts/u, name);
    assert.match(job, /- [*&]download-cli[^]*?- [*&]use-cli[^]*?uses: \.\/$/mu, name);
    assert.match(job, /FALLOW_SKIP_BINARY_VERIFY: "1"/u, name);
    assert.doesNotMatch(job, /^ +version:/mu, name);
    const action = workflowSteps(job).find((step) => step.includes("uses: ./\n"));
    assert.doesNotMatch(action, /^ +if:/mu, name);
  }
});

test("Action PR comment smoke verifies the author that the broker outcome implies", () => {
  const workflow = readWorkflow(".github/workflows/test-action.yml");
  const job = indentedBlock(workflow, "test-comment", 2);

  assert.match(job, /permissions:\n\s+contents: read\n\s+id-token: write\n\s+pull-requests: write/);
  assert.match(
    job,
    /if: github\.event_name == 'pull_request' && github\.event\.pull_request\.head\.repo\.full_name == github\.repository/,
  );
  assert.match(job, /"\$COMMENT_COUNT" -ne 1/);
  assert.match(job, /COMMENT_AUTHOR=.*jq -r '\.\[0\]\.user\.login \/\/ empty'/);
  // A broker fallback posts as github-actions[bot], so the author check reads
  // the recorded outcome instead of a fixed author.
  assert.match(
    job,
    /COMMENT_AUTHOR="\$COMMENT_AUTHOR" node \.github\/scripts\/check-comment-author\.mjs/,
  );
  assert.doesNotMatch(job, /EXPECTED_COMMENT_AUTHOR/);
});

test("CI caches are scoped to the analyzed root", () => {
  const action = readWorkflow("action.yml");
  const actionDoc = readParsedWorkflow("action.yml");
  const cacheKeyScript = readFileSync("action/scripts/cache-key.sh", "utf8");
  const cacheKey = action.match(/^\s+key: fallow-cache-.*$/m)?.[0];
  const restoreKey = action.match(/^\s+fallow-cache-\$\{\{ runner\.os \}\}[^\n]*$/m)?.[0];
  const steps = actionDoc.runs.steps;
  const cacheIndex = steps.findIndex((step) => step.name === "Cache analysis results");
  const recordIndex = steps.findIndex((step) => step.name === "Record restored analysis cache");

  // `restore-keys` are literal string-prefix matches, so interpolating the
  // root raw does NOT partition roots: the restore prefix for
  // `root=packages/app` is a literal prefix of the real key for
  // `root=packages/app-admin`, and the first job restores the second's parse
  // cache. Only a fixed-width digest ends the root segment at a known length.
  assert.match(
    action,
    /run: bash "\$\{GITHUB_ACTION_PATH\}\/action\/scripts\/cache-key\.sh" prepare/,
    "Action must derive its cache key through action/scripts/cache-key.sh",
  );
  assert.ok(cacheIndex >= 0, "Action must have a Cache analysis results step");
  assert.equal(
    steps[cacheIndex].if,
    "steps.fallow-cache-key.outputs.restore_cache == 'true'",
    "Cache analysis results must skip repeated restores for the same root in one job",
  );
  assert.equal(
    recordIndex,
    cacheIndex + 1,
    "Record restored analysis cache must immediately follow Cache analysis results",
  );
  assert.equal(
    steps[recordIndex].if,
    "steps.fallow-cache-key.outputs.restore_cache == 'true'",
    "Record restored analysis cache must run only when the cache step ran",
  );
  assert.match(
    steps[recordIndex].run ?? "",
    /bash "\$\{GITHUB_ACTION_PATH\}\/action\/scripts\/cache-key\.sh" record/,
    "Action must record a restored analysis cache root after actions/cache succeeds",
  );
  assert.match(
    cacheKeyScript,
    /root_digest=%s\\n' "\$\{digest:0:16\}" >> "\$GITHUB_OUTPUT"/,
    "Action must derive a fixed-width digest of inputs.root for the cache key",
  );
  assert.match(
    cacheKey ?? "",
    /\$\{\{ steps\.fallow-cache-key\.outputs\.root_digest \}\}/,
    "Action cache key must scope on the root digest",
  );
  assert.doesNotMatch(
    cacheKey ?? "",
    /\$\{\{ inputs\.root \}\}-/,
    "the raw root must not form a key segment: its restore prefix bleeds into a longer sibling root",
  );
  assert.match(
    restoreKey ?? "",
    /\$\{\{ steps\.fallow-cache-key\.outputs\.root_digest \}\}-$/,
    "Action restore-keys must end on the fixed-width root digest so a matrix over roots cannot restore a sibling cache",
  );

  // The GitLab twin needs no digest: GitLab rejects "/" inside a cache key, so
  // the root cannot be interpolated at all, and GitLab matches cache keys
  // exactly. Configuring `fallback_keys` would introduce prefix matching and
  // with it the same bleed, so its absence is part of the invariant.
  const gitlabCache = indentedBlock(readWorkflow("ci/gitlab-ci.yml"), "cache", 2);

  assert.match(gitlabCache, /key: "fallow-\$\{CI_COMMIT_REF_SLUG\}-\$\{CI_JOB_NAME_SLUG\}"/);
  assert.match(gitlabCache, /^\s+- \$\{FALLOW_ROOT\}\/\.fallow\/$/m);
  assert.doesNotMatch(
    gitlabCache,
    /fallback_keys/,
    "GitLab cache keys are exact matches; a fallback key list would reintroduce prefix bleed",
  );
  // A survived mutant or another error finding fails the job by default.
  // GitLab saves a cache only after a successful job unless `when: always` is
  // set, so without it a failed run loses its mutation results and the next
  // run cannot continue a partial run.
  assert.match(
    gitlabCache,
    /^\s+when: always$/m,
    "the GitLab cache must be saved when the job fails, as the Action saves its mutation cache with always()",
  );
});

const rustSourceFiles = (dir) =>
  readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) return entry.name === "target" ? [] : rustSourceFiles(path);
    return entry.name.endsWith(".rs") ? [path.split("\\").join("/")] : [];
  });

test("Windows cfg detection covers the attribute and macro forms", () => {
  for (const line of [
    "#[cfg(windows)]",
    '#[cfg(target_os = "windows")]',
    "#[cfg(not(unix))]",
    "#[cfg(all(test, windows))]",
    'let normalized = if cfg!(any(target_os = "macos", target_os = "windows")) {',
    "if cfg!(windows) {",
    '#[cfg_attr(windows, ignore = "unix only")]',
    "#![cfg_attr(\n    not(unix),\n    allow(dead_code)\n)]",
    "#[cfg(\n    windows,\n)]",
    "#[cfg(all(not(miri), windows))]",
    '#[cfg(not(target_family = "unix"))]',
    "const QUOTE: char = '\"';\n#[cfg(windows)]\nfn f() {}",
  ]) {
    assert.ok(hasWindowsSpecificCode(line), `expected a Windows cfg match: ${line}`);
  }
  for (const line of [
    "#[cfg(unix)]",
    "#[cfg(not(windows))]",
    "#[cfg(any(unix, windows))]",
    "// #[cfg(windows)]",
    "/* outer /* inner */ #[cfg(windows)] */",
    'const TEXT: &str = "#[cfg(windows)]";',
    '#[cfg_attr(unix, doc = "windows")]',
  ]) {
    assert.ok(!hasWindowsSpecificCode(line), `expected no Windows cfg match: ${line}`);
  }
});

// Code behind a Windows cfg never compiles or runs on the Ubuntu jobs. A pull
// request that changes such a file must start a Windows job, or a Windows-only
// lint or failure reaches main unseen. Test files under `tests/` are in scope
// too: the Windows job builds and lints every test target of its packages.
test("every Rust file with Windows-specific code starts a Windows CI job", () => {
  const windowsPaths = windowsFilterPaths(readWorkflow(".github/workflows/ci.yml"));
  const windowsFiles = rustSourceFiles("crates").filter((path) =>
    hasWindowsSpecificCode(readFileSync(path, "utf8")),
  );
  const uncovered = windowsFiles.filter((path) => !matchesListedPath(windowsPaths, path));
  const missing = windowsPaths.filter((path) => !path.endsWith("/**") && !existsSync(path));

  assert.deepEqual(missing, [], "remove or rename these stale Windows filter entries");

  assert.ok(windowsFiles.includes("crates/engine/src/write_guard.rs"));
  assert.deepEqual(
    uncovered,
    [],
    "add these files to the windows-rust path filter in .github/workflows/ci.yml",
  );
});

// The Windows job lints only the packages it names with `-p`. A crate with
// Windows-specific code that is not in that list starts the job but is never
// linted on Windows, so a Windows-only clippy failure reaches main unseen.
test("the Windows clippy step lints every crate with Windows-specific code", () => {
  const linted = windowsLintedPackages(readWorkflow(".github/workflows/ci.yml"));
  const packageOf = (path) => packageName(readFileSync(manifestOf(path), "utf8"));
  const windowsPackages = new Set(
    rustSourceFiles("crates")
      .filter((path) => hasWindowsSpecificCode(readFileSync(path, "utf8")))
      .map(packageOf),
  );
  const unlinted = [...windowsPackages].filter((name) => !linted.has(name)).toSorted();

  assert.deepEqual(
    unlinted,
    [],
    "add these packages to the windows-rust clippy step in .github/workflows/ci.yml",
  );
});

test("regular CI keeps affected checks on Ubuntu", () => {
  const workflow = readWorkflow(".github/workflows/ci.yml");
  const npmPackage = JSON.parse(readFileSync("npm/fallow/package.json", "utf8"));
  const windowsRustPaths = listedPaths(indentedBlock(workflow, "windows-rust", 12));
  const windowsTypeAwarePaths = listedPaths(indentedBlock(workflow, "windows-type-aware", 12));
  const vscodePaths = listedPaths(indentedBlock(workflow, "vscode", 12));
  const checkJob = indentedBlock(workflow, "check", 2);
  const windowsRustJob = indentedBlock(workflow, "windows-rust", 2);
  const windowsClippyJob = indentedBlock(workflow, "windows-clippy", 2);
  const windowsDriftJob = indentedBlock(workflow, "windows-drift", 2);
  const windowsTypeAwareJob = indentedBlock(workflow, "windows-type-aware", 2);
  const vscodePackageTargetsJob = indentedBlock(workflow, "vscode-package-targets", 2);
  const vscodeTargetHostJob = indentedBlock(workflow, "vscode-target-host", 2);
  const zedJob = indentedBlock(workflow, "zed", 2);
  const aggregateJob = indentedBlock(workflow, "ci-ok", 2);
  const workflowWithoutWindowsJobs = workflow
    .replace(windowsRustJob, "")
    .replace(windowsClippyJob, "")
    .replace(windowsDriftJob, "")
    .replace(windowsTypeAwareJob, "")
    .replace(vscodePackageTargetsJob, "")
    .replace(vscodeTargetHostJob, "");

  assert.doesNotMatch(workflowWithoutWindowsJobs, /windows-latest|windows-11-arm|macos-latest/);
  for (const job of [checkJob, indentedBlock(workflow, "check-lint", 2)]) {
    assert.match(job, /runs-on:.*\|\| \x27ubuntu-26.04\x27/);
    assert.match(job, /timeout-minutes: 30/);
    assert.doesNotMatch(job, /matrix\.(?!partition\b)|windows-latest|macos-latest/);
  }
  assert.match(vscodePackageTargetsJob, /runs-on: ubuntu-26.04/);
  // The darwin-x64 leg runs only in release validation and in the release
  // host smoke. The macos-15-intel queue held each CI run on main.
  assert.match(vscodeTargetHostJob, /linux-x64[\s\S]*win32-x64/u);
  assert.doesNotMatch(vscodeTargetHostJob, /target: darwin-x64/u);
  assert.doesNotMatch(
    workflow,
    /os: macos-|runs-on: macos-/u,
    "CI must not wait for a macOS runner",
  );
  assert.match(windowsRustJob, /needs: changes/);
  assert.match(windowsRustJob, /if: needs\.changes\.outputs\.windows-rust == 'true'/);
  assert.match(windowsRustJob, /runs-on: windows-latest/);
  assert.ok(windowsRustPaths.includes("crates/core/src/discover/walk.rs"));
  assert.ok(windowsRustPaths.includes("crates/core/src/plugins/manifest_entries.rs"));
  assert.ok(
    windowsRustPaths.includes("crates/core/tests/integration_test/symlink_root_containment.rs"),
  );
  assert.ok(windowsRustPaths.includes("crates/engine/src/repo_refs.rs"));
  // The write guard names the Windows null device, and its CLI test runs only
  // on Windows.
  assert.ok(windowsRustPaths.includes("crates/engine/src/write_guard.rs"));
  assert.ok(windowsRustPaths.includes("crates/cli/src/write_scope.rs"));
  assert.ok(windowsRustPaths.includes("crates/cli/tests/integration/exit_code_tests.rs"));
  assert.ok(windowsRustPaths.includes("crates/cli/src/signal/**"));
  assert.ok(windowsRustPaths.includes("crates/lsp/**"));
  // Release Validation runs the drift harness on Linux only, so a harness
  // change must run on Windows on the pull request.
  assert.ok(windowsRustPaths.includes("crates/cli/tests/drift/**"));
  // The drift harness has its own Windows job with the same trigger, so it
  // runs in parallel with the Windows test job.
  assert.match(windowsDriftJob, /needs: changes/);
  assert.equal(
    windowsDriftJob.match(/^    if: (.+)$/m)?.[1],
    windowsRustJob.match(/^    if: (.+)$/m)?.[1],
  );
  assert.match(windowsDriftJob, /runs-on: windows-latest/);
  assert.match(
    windowsDriftJob,
    /^[ \t]+run: cargo build -p fallow-cli -p fallow-mcp -p fallow-lsp --bin fallow-mcp --bin fallow-lsp --test drift$/m,
  );
  assert.match(
    windowsDriftJob,
    /^[ \t]+run: cargo test -p fallow-cli -p fallow-mcp -p fallow-lsp --test drift -- --include-ignored$/m,
  );
  assert.doesNotMatch(windowsRustJob, /--test drift|cargo build -p fallow-mcp/);
  // Check path separators on Windows before the weekly release validation.
  assert.ok(windowsRustPaths.includes("crates/config/**"));
  assert.ok(windowsRustPaths.includes("crates/types/**"));
  assert.ok(windowsRustPaths.includes("crates/io/**"));
  // One nextest run selects the Windows-sensitive tests. Each filter group
  // must stay, or a platform regression is invisible until release validation.
  assert.match(windowsRustJob, /tool: cargo-nextest/);
  assert.match(windowsRustJob, /cargo nextest run --profile ci[\s\S]*-p fallow-io[\s\S]*-E /);
  for (const group of [
    "package(fallow-engine) & (test(changed_files::tests) | test(churn::tests) | test(repo_refs::tests) | test(write_guard::tests))",
    "binary_id(fallow-cli::integration) & test(/^exit_code_tests::.*null_device/)",
    "package(fallow-core) & test(symlink)",
    "package(fallow-core) & kind(lib)",
    "package(fallow-extract) & test(cache::model::)",
    "package(fallow-lsp) & test(windows_initialization_publishes_uri_safe_diagnostics)",
    "package(fallow-mcp) & test(completed_success_cleans_descendant_process_tree)",
    "package(fallow-process) & test(windows_job_object_terminates_descendants_without_taskkill_lookup)",
    "package(fallow-process) & (test(nested_managed_process_tree_terminates_inherited_child) | test(an_exited_process_with_an_open_handle_is_not_alive))",
    "package(fallow-engine) & test(an_exited_owner_with_an_open_handle_is_dead)",
    "(package(fallow-config) | package(fallow-types) | package(fallow-io)) & kind(lib)",
    "package(fallow-graph) & (test(package_source) | test(resolve_honors_) | test(static_dir_relative_path_safety))",
    "package(fallow-graph) & test(tsconfig_scope::tests)",
    "package(fallow-graph) & test(resolve::fallbacks::tests)",
    "package(fallow-code-mode) & kind(lib)",
    "package(fallow-engine) & test(programmatic::runtime::fix::commit::)",
    "binary_id(fallow-core::integration_test) & test(/^config_working_directory::/)",
    "binary_id(fallow-cli::integration) & test(workspace_audit_type_aware_complete_ignores_outside_workspace_without_tsconfig)",
    "test(regression_flag_scope_tests::schema_two_recovery_from_another_directory)",
    "package(fallow-type-aware) & test(protocol_path_accepts_windows_verbatim_paths_within_root)",
    "package(fallow-similar) & test(discovery_only_accepts_a_sibling_file)",
    "(binary_id(fallow-multicall::integration) & test(/^parity::/))",
  ]) {
    assert.ok(windowsRustJob.includes(group), `Windows nextest filter is missing ${group}`);
  }
  assert.match(windowsRustJob, /name: nextest-junit-windows-rust/);
  assert.match(windowsClippyJob, /needs: changes/);
  assert.equal(
    windowsClippyJob.match(/^    if: (.+)$/m)?.[1],
    windowsRustJob.match(/^    if: (.+)$/m)?.[1],
  );
  assert.match(windowsClippyJob, /runs-on: windows-latest/);
  assert.match(
    windowsClippyJob,
    /^[ \t]+run: cargo clippy -p fallow-cli -p fallow-code-mode -p fallow-connect -p fallow-coverage-runner -p fallow-core -p fallow-engine -p fallow-extract -p fallow-lsp -p fallow-mcp -p fallow-graph -p fallow-type-aware -p fallow-similar -p fallow-multicall -p fallow-mutation-runner -p fallow-config -p fallow-process -p fallow-output -p fallow-types -p fallow-io --all-targets -- -D warnings$/m,
  );
  assert.match(windowsTypeAwareJob, /needs: changes/);
  assert.match(windowsTypeAwareJob, /if: "?needs\.changes\.outputs\.windows-type-aware == 'true'/);
  assert.match(windowsTypeAwareJob, /runs-on: windows-latest/);
  assert.ok(windowsTypeAwarePaths.includes("npm/fallow/scripts/**"));
  assert.equal(npmPackage.scripts.test, "node --test scripts/*.test.js vitest.test.mjs");
  assert.match(windowsTypeAwareJob, /npm --prefix npm\/fallow test/);
  assert.ok(windowsTypeAwarePaths.includes("npm/fallow/package.json"));
  assert.ok(windowsTypeAwarePaths.includes("npm/fallow/bin/**"));
  assert.ok(windowsTypeAwarePaths.includes("tools/type-aware-sidecar/**"));
  assert.ok(windowsTypeAwarePaths.includes("editors/vscode/scripts/package-type-aware.mjs"));
  assert.ok(
    windowsTypeAwarePaths.includes("editors/vscode/scripts/verify-packaged-type-aware.mjs"),
  );
  assert.ok(windowsTypeAwarePaths.includes("crates/type-aware/src/type_aware/transport/**"));
  assert.match(windowsTypeAwareJob, /cargo test -p fallow-type-aware type_aware::transport/);
  assert.match(windowsTypeAwareJob, /type-aware-windows-candidate-smoke\.mjs/);
  assert.doesNotMatch(windowsTypeAwareJob, /pnpm package|verify:vsix|FALLOW_EXTENSION_PATH/);
  assert.match(vscodePackageTargetsJob, /package:variants/);
  assert.match(vscodePackageTargetsJob, /test:packaging/);
  assert.ok(vscodePaths.includes(".github/workflows/release.yml"));
  assert.ok(vscodePaths.includes(".github/workflows/release-validation.yml"));
  assert.match(vscodeTargetHostJob, /verify:vsix/);
  assert.match(vscodeTargetHostJob, /FALLOW_EXTENSION_PATH=/);
  assert.match(vscodeTargetHostJob, /FALLOW_BIN:/);
  assert.match(vscodeTargetHostJob, /FALLOW_LSP_BIN:/);
  assert.match(vscodeTargetHostJob, /name: Run exact target VSIX host smoke/);
  assert.match(zedJob, /runs-on: ubuntu-26.04/);
  assert.doesNotMatch(zedJob, /matrix\.|windows-latest|macos-latest/);
  assert.throws(() => indentedBlock(workflow, "windows-arm64", 2), /missing windows-arm64 block/);
  assert.throws(
    () => indentedBlock(workflow, "windows-audit-smoke", 2),
    /missing windows-audit-smoke block/,
  );
  assert.match(aggregateJob, /windows-rust/);
  assert.match(aggregateJob, /windows-clippy/);
  assert.match(aggregateJob, /windows-drift/);
  assert.match(aggregateJob, /windows-type-aware/);
  assert.match(aggregateJob, /needs: \[[^\n]*\bzed\b[^\n]*\]/);
  assert.doesNotMatch(aggregateJob, /windows-audit-smoke|windows-arm64/);
});

/** The workspace `rust-version`, with a `.0` patch added when Cargo.toml omits it. */
const workspaceMsrvToolchain = () => {
  const rustVersion = readFileSync("Cargo.toml", "utf8").match(/^rust-version = "([^"]+)"$/mu)?.[1];
  assert.ok(rustVersion, "Cargo.toml declares a workspace rust-version");
  return rustVersion.split(".").length === 2 ? `${rustVersion}.0` : rustVersion;
};

test("MSRV CI forces the Cargo.toml rust-version despite the repository toolchain override", () => {
  const workflow = readWorkflow(".github/workflows/ci.yml");
  const msrvJob = indentedBlock(workflow, "msrv", 2);
  const toolchain = workspaceMsrvToolchain().replaceAll(".", "\\.");

  assert.match(msrvJob, new RegExp(`RUSTUP_TOOLCHAIN: ${toolchain}$`, "mu"));
  assert.match(msrvJob, new RegExp(`toolchain: '${toolchain}'$`, "mu"));
  assert.match(msrvJob, /^\s+run: cargo check --workspace --locked --offline$/mu);
});

test("MSRV CI fetches locked dependencies with patched Cargo before offline compilation", () => {
  const workflow = readWorkflow(".github/workflows/ci.yml");
  const msrvJob = indentedBlock(workflow, "msrv", 2);
  const fetch = "cargo +1.98.1 fetch --locked";
  const compile = "cargo check --workspace --locked --offline";

  assert.match(msrvJob, /rustup toolchain install 1\.98\.1 --profile minimal --no-self-update/);
  assert.ok(msrvJob.includes(fetch), "patched Cargo fetches the existing lockfile");
  assert.ok(msrvJob.indexOf(fetch) < msrvJob.indexOf(compile), "fetch runs before compilation");
});

test("release runs the Windows tests, NAPI and lint checks without credentials", () => {
  const releaseWorkflow = readWorkflow(".github/workflows/release.yml");
  const validationWorkflow = readWorkflow(".github/workflows/release-validation.yml");
  const job = indentedBlock(validationWorkflow, "windows-verify", 2);
  const napiJob = indentedBlock(validationWorkflow, "windows-napi", 2);
  const lintJob = indentedBlock(validationWorkflow, "windows-lint", 2);
  const vscodePackageJob = indentedBlock(validationWorkflow, "vscode-package-targets", 2);
  const vscodeTargetJob = indentedBlock(validationWorkflow, "vscode-target-host", 2);
  const buildJob = indentedBlock(releaseWorkflow, "build", 2);

  assert.match(buildJob, /target: x86_64-pc-windows-msvc/);
  assert.match(buildJob, /target: aarch64-pc-windows-msvc/);
  assert.match(buildJob, /os: windows-11-arm/);
  for (const windowsJob of [job, napiJob, lintJob]) {
    assert.match(windowsJob, /runs-on: windows-latest/);
    assert.match(windowsJob, /permissions:\n\s+contents: read/);
    assert.doesNotMatch(windowsJob, /id-token: write|contents: write|secrets\./);
    assert.doesNotMatch(windowsJob, /continue-on-error|^ {4}needs:/mu);
    assert.ok(
      windowsJob.includes(
        "    if: ${{ !inputs.ledger && !inputs.check_size && github.event.schedule != '0 5 * * 0,2-6' }}\n",
      ),
    );
    assert.match(windowsJob, /run: git diff --exit-code/);
  }
  assert.match(lintJob, /npm --prefix npm\/fallow test/);
  assert.match(lintJob, /windows-child-process\.test\.mjs/);
  assert.match(
    job,
    /name: Install type-aware sidecar dependencies[\s\S]*npm ci --prefix tools\/type-aware-sidecar --no-audit --no-fund --ignore-scripts[\s\S]*name: Run workspace tests/,
  );
  // The partitions of the matrix must cover the whole suite, and each step
  // that one partition runs must name a partition of the matrix.
  const partitions = job.match(/^ {8}partition: \[([\d, ]+)\]$/mu)[1].split(", ");
  assert.deepEqual(
    partitions,
    partitions.map((_, index) => String(index + 1)),
  );
  assert.ok(
    job.includes(
      `run: cargo nextest run --profile ci --workspace --lib --bins --tests --examples --partition hash:\${{ matrix.partition }}/${partitions.length}\n`,
    ),
  );
  assert.ok(job.includes(`name: Windows tests (\${{ matrix.partition }}/${partitions.length})\n`));
  assert.equal(partitions.length, 4);
  assert.match(job, /fail-fast: false/);
  for (const [, partition] of job.matchAll(/^ {8}if: .*matrix\.partition == '?(\d+)/gmu)) {
    assert.ok(partitions.includes(partition), `partition ${partition} is in the matrix`);
  }
  assert.match(
    job,
    /cargo test -p fallow-coverage-runner --no-fail-fast --features test-sidecar-key/,
  );
  assert.match(lintJob, /cargo test -p fallow-cli --features schema-emit/);
  assert.match(lintJob, /node --test scripts\/subgenerator-staging\.test\.mjs/);
  assert.match(lintJob, /npm run generate:contracts:check/);
  assert.match(lintJob, /cargo clippy --workspace --all-targets -- -D warnings/);
  assert.match(lintJob, /cargo clippy -p fallow-cli --features test-sidecar-key/);
  assert.match(lintJob, /cargo clippy -p fallow-cli --features schema-emit/);
  assert.match(lintJob, /cargo fmt --all -- --check/);
  assert.match(napiJob, /npm run publish:prepare/);
  assert.match(napiJob, /cd crates\/napi && npm test/);
  assert.match(
    vscodeTargetJob,
    /name: Initialize pnpm store on Windows[\s\S]*if: runner\.os == 'Windows'[\s\S]*pnpm store path --silent[\s\S]*New-Item -ItemType Directory -Force -Path \$store/,
  );
  assert.match(vscodeTargetJob, /verify:vsix/);
  assert.match(vscodeTargetJob, /FALLOW_LSP_BIN:/);
  // CI runs only the Linux and Windows legs, so release validation must keep
  // the darwin-x64 leg on its own macOS runner.
  assert.match(vscodeTargetJob, /- os: macos-15-intel\n\s+target: darwin-x64/u);
  assert.match(vscodePackageJob, /name: validation-vscode-targets/);
  assert.match(vscodePackageJob, /test:packaging/);
  assert.doesNotMatch(vscodePackageJob, /name: fallow-vscode-targets/);
  assert.match(lintJob, /type-aware-windows-candidate-smoke\.mjs/);
  assert.match(lintJob, /FALLOW_CANDIDATE_BIN:/);
  assert.match(job, /audit_orphan_sweep_removes_dead_pid_worktree/);
  // The binary has no tests, so `--bin` selects none.
  assert.match(
    job,
    /cargo test -p fallow-mcp --lib\n\s+server::tests::run::run_fallow_timeout_terminates_and_reaps_windows_job_tree\n/,
  );
});

test("release runs the test suite natively on arm64 Linux and Apple Silicon", () => {
  const workflow = readParsedWorkflow(".github/workflows/release-validation.yml");
  const job = workflow.jobs["arm64-verify"];
  const napiJob = workflow.jobs["arm64-napi"];

  // The release cross-compiles the Linux arm64 binaries, so these jobs are the
  // only native Linux arm64 test run before publication.
  for (const arm64Job of [job, napiJob]) {
    assert.ok(arm64Job, "release validation has both arm64 jobs");
    assert.equal(arm64Job["runs-on"], "${{ matrix.os }}");
    assert.equal(arm64Job.strategy["fail-fast"], false);
    assert.equal(
      arm64Job.if,
      "${{ !inputs.ledger && !inputs.check_size && github.event.schedule != '0 5 * * 0,2-6' }}",
    );
    assert.deepEqual(arm64Job.permissions, { contents: "read" });
    assert.doesNotMatch(JSON.stringify(arm64Job), /secrets\.|continue-on-error/u);
  }

  // The partitions of each runner must cover the whole suite one time.
  const partitionsOf = {};
  for (const { os, partition, partitions } of job.strategy.matrix.include) {
    (partitionsOf[os] ??= []).push(`${partition}/${partitions}`);
  }
  assert.deepEqual(partitionsOf, {
    "ubuntu-24.04-arm": ["1/1"],
    "macos-15": ["1/2", "2/2"],
  });
  const tests = job.steps.find(({ name }) => name === "Run workspace tests");
  assert.equal(
    tests.run,
    "cargo nextest run --profile ci --workspace --lib --bins --tests --examples --partition hash:${{ matrix.partition }}/${{ matrix.partitions }}",
  );
  assert.equal(tests.if, undefined);
  // Partition 1 exists on each runner, so each runner runs this step once.
  const coverage = job.steps.find(({ name }) => name === "Run runtime-coverage integration tests");
  assert.equal(coverage.if, "matrix.partition == 1");
  assert.match(coverage.run, /-p fallow-coverage-runner .*--features test-sidecar-key/u);

  assert.deepEqual(
    napiJob.strategy.matrix.include.map(({ os }) => os),
    ["ubuntu-24.04-arm", "macos-15"],
  );
});

test("release validation runs 512 random drift cases on GitHub runners", () => {
  const { jobs } = readParsedWorkflow(".github/workflows/release-validation.yml");
  const job = jobs["drift-full"];
  const parts = job.strategy.matrix.part;
  assert.deepEqual(
    parts,
    parts.map((_, index) => index + 1),
  );
  assert.ok(job.name.includes(`\${{ matrix.part }}/${parts.length}`), job.name);
  assert.equal(job.strategy["fail-fast"], false);
  const harness = job.steps.find(({ name }) => name === "Run drift harness");
  assert.equal(Number(harness.env.FALLOW_DRIFT_CASES) * parts.length, 512);
  // With a fixed seed, each job would run the same cases.
  assert.equal(harness.env.FALLOW_DRIFT_SEED, "random");
  assert.match(harness.run, /--test drift -- --include-ignored$/u);

  assert.equal(job["runs-on"], "ubuntu-26.04");
  assert.equal(job.needs, undefined);
  assert.equal(jobs["heavy-runner"], undefined);
  assert.doesNotMatch(
    readWorkflow(".github/workflows/release-validation.yml"),
    /blacksmith/iu,
    "release validation uses only GitHub runners",
  );
});

test("the release loads each NAPI addon that its build runner can load", () => {
  const job = readParsedWorkflow(".github/workflows/release.yml").jobs["build-napi"];
  // The CPU and the libc of each runner. A container replaces the libc.
  const hosts = {
    "macos-latest": "aarch64-apple-darwin",
    "ubuntu-26.04": "x86_64-unknown-linux-gnu",
    "windows-latest": "x86_64-pc-windows-msvc",
    "windows-11-arm": "aarch64-pc-windows-msvc",
  };
  const legs = job.strategy.matrix.include;
  for (const { target, os, container, smoke } of legs) {
    assert.ok(hosts[os], `name the host target of ${os}`);
    if (container) assert.match(container, /^rust:[\d.]+-bullseye@/u, "a glibc container");
    assert.equal(smoke, hosts[os] === target ? true : undefined, target);
  }
  assert.equal(legs.filter(({ smoke }) => smoke).length, 4);

  const indexOf = (name) => {
    const index = job.steps.findIndex((step) => step.name === name);
    assert.notEqual(index, -1, name);
    return index;
  };
  const smokeAt = indexOf("Run NAPI smoke test on the built addon");
  const uploadAt = indexOf("Upload NAPI addon");
  const lastBuildAt = job.steps.findLastIndex(({ run }) => /napi build/u.test(run ?? ""));
  // A failure stops the upload, and no step replaces the tested file.
  assert.ok(lastBuildAt < smokeAt, "the test uses the built addon");
  // Fallow ignores the config of a parent directory that another user owns. The
  // container user is root, and the runner user owns the checkout directory.
  const ownAt = indexOf("Own the checkout directory in the container");
  assert.ok(ownAt < smokeAt, "the container user owns the checkout before the test");
  assert.deepEqual(job.steps[ownAt], {
    name: "Own the checkout directory in the container",
    if: "matrix.smoke && matrix.container",
    run: 'chown "$(id -u):$(id -g)" "$GITHUB_WORKSPACE"',
  });
  assert.equal(uploadAt, smokeAt + 1, "the job uploads the tested addon");
  const smokeStep = job.steps[smokeAt];
  assert.deepEqual(smokeStep, {
    name: "Run NAPI smoke test on the built addon",
    if: "matrix.smoke",
    run: "cd crates/napi && npm test",
  });
  assert.equal(job.steps[uploadAt].with.path, "crates/napi/fallow-node.${{ matrix.npm_dir }}.node");
  assert.deepEqual(job.permissions, { contents: "read" });
  assert.doesNotMatch(JSON.stringify(job), /secrets\.|id-token/u);
});

/** Each `napi build` command in the steps of a job. Each must select the release profile. */
const napiReleaseBuildCommands = ({ steps = [] }) => {
  const commands = steps.flatMap(({ run }) =>
    (run ?? "").split(/&&|\|\||;|\n/u).filter((command) => /\bnapi\s+build\b/u.test(command)),
  );
  for (const command of commands) {
    // Without this argument, the NAPI CLI makes a debug build.
    assert.deepEqual(
      Array.from(command.matchAll(/--profile[ =](\S+)/gu), (match) => match[1]),
      ["napi-release"],
      `this command must select the napi-release profile: ${command.trim()}`,
    );
  }
  return commands;
};

/** The smoke test of a NAPI validation job runs on each leg, and a failure stops the job. */
const assertNapiValidationSmoke = (id, job) => {
  const smokeAt = job.steps.findIndex(({ name }) => name === "Run NAPI smoke test");
  assert.notEqual(smokeAt, -1, `${id} has no NAPI smoke test`);
  assert.deepEqual(
    job.steps[smokeAt],
    { name: "Run NAPI smoke test", run: "cd crates/napi && npm test" },
    `${id} must run the NAPI smoke test without a condition`,
  );
  const lastBuildAt = job.steps.findLastIndex(({ run }) => /\bnapi\s+build\b/u.test(run ?? ""));
  assert.ok(lastBuildAt < smokeAt, `${id} tests the addon that it builds`);
  assert.equal(job["continue-on-error"], undefined, id);
};

test("each NAPI validation job runs the smoke test on each leg", () => {
  const { jobs } = readParsedWorkflow(".github/workflows/release-validation.yml");
  for (const id of ["arm64-napi", "windows-napi"]) {
    assertNapiValidationSmoke(id, jobs[id]);
    const mutate = (change) => {
      const job = structuredClone(jobs[id]);
      change(
        job.steps.find(({ name }) => name === "Run NAPI smoke test"),
        job,
      );
      return () => assertNapiValidationSmoke(id, job);
    };
    const condition = /without a condition/u;
    assert.throws(
      mutate((step) => (step.if = "matrix.fast_build")),
      condition,
    );
    assert.throws(
      mutate((step) => (step["continue-on-error"] = true)),
      condition,
    );
    assert.throws(
      mutate((step, job) => job.steps.splice(job.steps.indexOf(step), 1)),
      /has no NAPI smoke test/u,
    );
  }
});

test("each release and validation NAPI build selects the napi-release profile", () => {
  const release = readParsedWorkflow(".github/workflows/release.yml").jobs["build-napi"];
  const { jobs } = readParsedWorkflow(".github/workflows/release-validation.yml");
  for (const [job, count] of [
    [release, 2],
    [jobs["arm64-napi"], 2],
    [jobs["windows-napi"], 1],
  ]) {
    assert.equal(napiReleaseBuildCommands(job).length, count);
    for (const [index, { run }] of job.steps.entries()) {
      if (!/\bnapi\s+build\b/u.test(run ?? "")) continue;
      const debug = structuredClone(job);
      debug.steps[index].run = run.replace("--profile napi-release ", "");
      assert.throws(() => napiReleaseBuildCommands(debug), /must select the napi-release profile/u);
    }
  }
});

const NAPI_FAST_PROFILE = {
  CARGO_PROFILE_NAPI_RELEASE_LTO: "thin",
  CARGO_PROFILE_NAPI_RELEASE_CODEGEN_UNITS: "16",
};

/**
 * The profile of each NAPI build leg in release validation, by runner, and the
 * legs that break the rule: a fast build is allowed only for a target that
 * `build-napi` of the release tests with `smoke: true`.
 */
const napiValidationBuilds = (validation, release) => {
  const targets = {
    "ubuntu-24.04-arm": "aarch64-unknown-linux-gnu",
    "macos-15": "aarch64-apple-darwin",
    "windows-latest": "x86_64-pc-windows-msvc",
  };
  const applies = {
    undefined: () => true,
    "matrix.fast_build": (leg) => leg.fast_build === true,
    "${{ !matrix.fast_build }}": (leg) => leg.fast_build !== true,
  };
  const smoked = new Set(
    release.jobs["build-napi"].strategy.matrix.include
      .filter(({ smoke }) => smoke === true)
      .map(({ target }) => target),
  );
  const profiles = {};
  const violations = [];
  for (const job of Object.values(validation.jobs)) {
    const builds = (job.steps ?? []).filter(({ run }) => /napi build/u.test(run ?? ""));
    if (builds.length === 0) continue;
    for (const leg of job.strategy?.matrix.include ?? [{ os: job["runs-on"] }]) {
      const steps = builds.filter((step) => applies[step.if](leg));
      assert.equal(steps.length, 1, `${leg.os} builds the addon once`);
      assert.ok(targets[leg.os], `name the target of ${leg.os}`);
      const fast = steps[0].env !== undefined;
      if (fast) assert.deepEqual(steps[0].env, NAPI_FAST_PROFILE, leg.os);
      profiles[leg.os] = fast ? "fast" : "shipped";
      if (fast && !smoked.has(targets[leg.os])) violations.push(targets[leg.os]);
    }
  }
  return { profiles, violations };
};

test("release validation uses the fast NAPI build only for an addon that the release tests", () => {
  const validation = readParsedWorkflow(".github/workflows/release-validation.yml");
  const release = readParsedWorkflow(".github/workflows/release.yml");
  assert.deepEqual(napiValidationBuilds(validation, release), {
    profiles: { "windows-latest": "fast", "ubuntu-24.04-arm": "shipped", "macos-15": "fast" },
    violations: [],
  });
  // A build step can also get the override from a job, the workflow or
  // `GITHUB_ENV`, so the file names each variable only in the two fast steps.
  for (const key of Object.keys(NAPI_FAST_PROFILE)) {
    const source = readWorkflow(".github/workflows/release-validation.yml");
    assert.equal(source.split(key).length - 1, 2, key);
  }
  assert.doesNotMatch(readWorkflow(".github/workflows/release.yml"), /CARGO_PROFILE_NAPI/u);

  // Mutation: a fast Linux arm64 build leaves that target without a test of
  // the shipped profile.
  const fastLinux = structuredClone(validation);
  for (const leg of fastLinux.jobs["arm64-napi"].strategy.matrix.include) leg.fast_build = true;
  assert.deepEqual(napiValidationBuilds(fastLinux, release).violations, [
    "aarch64-unknown-linux-gnu",
  ]);
  // Mutation: a release without smoke tests permits no fast build.
  const noSmoke = structuredClone(release);
  for (const leg of noSmoke.jobs["build-napi"].strategy.matrix.include) delete leg.smoke;
  assert.deepEqual(napiValidationBuilds(validation, noSmoke).violations.toSorted(), [
    "aarch64-apple-darwin",
    "x86_64-pc-windows-msvc",
  ]);
});

test("CodeQL analyze jobs always report a result", () => {
  const workflow = readWorkflow(".github/workflows/codeql.yml");
  const job = indentedBlock(workflow, "analyze", 2);

  // A job that a job-level `if` skips reports no result for its check, so
  // only the steps may skip.
  assert.doesNotMatch(job, /^ {4}if:/mu);
  assert.match(job, /language: \[rust, javascript-typescript, actions\]/u);
  assert.match(
    job,
    /ANALYZE: \$\{\{ matrix\.language != 'rust' \|\| github\.event_name != 'pull_request' \|\| needs\.changes\.outputs\.rust == 'true' \}\}/u,
  );
  assert.match(job, /codeql-action\/analyze@[0-9a-f]{40}[^\n]*\n\s+if: env\.ANALYZE == 'true'/u);
});

test("CodeQL analyzes Rust on main, and on a pull request only for its own configuration", async () => {
  const { runInNewContext } = await import("node:vm");
  const workflow = readWorkflow(".github/workflows/codeql.yml");
  const filter = indentedBlock(workflow, "changes", 2);
  const concurrency = indentedBlock(workflow, "concurrency", 0);

  // The Rust leg takes about 20 minutes, so a Rust source change must not
  // start it on a pull request. Pushes to main analyze every commit that
  // reaches a runner.
  assert.deepEqual(
    [...filter.matchAll(/^ {14}- '([^']+)'$/gmu)].map((match) => match[1]),
    [".github/codeql/**", ".github/workflows/codeql.yml"],
  );
  assert.match(concurrency, /^ {2}cancel-in-progress: false$/mu);
  const group = concurrency.match(/^ {2}group: (.+)$/mu)[1];
  const evaluate = (event_name, run_id) => {
    const ref = event_name === "pull_request" ? "refs/pull/1/merge" : "refs/heads/main";
    const github = { event_name, ref, run_id };
    return group.replace(/\$\{\{ (.+?) \}\}/gu, (_, expression) =>
      runInNewContext(expression, { github }),
    );
  };
  // A newer push replaces a queued analysis; a started one always finishes.
  assert.equal(evaluate("push", 1), evaluate("push", 2));
  assert.equal(evaluate("pull_request", 1), evaluate("pull_request", 2));
  assert.notEqual(evaluate("push", 1), evaluate("pull_request", 1));
  for (const event of ["schedule", "workflow_dispatch"]) {
    assert.notEqual(evaluate(event, 1), evaluate(event, 2));
  }
});

test("workflows without a push trigger never save a Rust cache", () => {
  // GitHub evicts the oldest caches when the repository is over its cache
  // limit, and this repository evicts within hours. A cache that a daily or
  // weekly run saves is gone before its next run, and it evicts the caches
  // that pull request jobs restore. A release keeps its caches, because a
  // re-run of a failed release job reuses them within minutes.
  // release-validation.yml also runs every week; that run saves nothing.
  const KEEPS_CACHE = new Set(["release.yml"]);
  const SAVE_IF = new Map([
    [
      "release-validation.yml",
      "${{ github.event_name != 'schedule' && github.ref == 'refs/heads/main' }}",
    ],
  ]);
  const checked = [];
  for (const file of readdirSync(".github/workflows").filter((name) => name.endsWith(".yml"))) {
    const workflow = readWorkflow(join(".github/workflows", file));
    if (!/uses: \.\/\.github\/actions\/(?:setup-rust|pgo-train)\n/u.test(workflow)) continue;
    const triggers = [...indentedBlock(workflow, "on", 0).matchAll(/^ {2}([a-z_]+):/gmu)].map(
      (match) => match[1],
    );
    if (triggers.includes("push") || KEEPS_CACHE.has(file)) continue;
    checked.push(file);
    const lines = workflow.split("\n");
    let steps = 0;
    lines.forEach((line, index) => {
      const step = /^( *)(- )?uses: \.\/\.github\/actions\/setup-rust\b/u.exec(line);
      if (!step) return;
      steps += 1;
      // The indent of the list item that holds this `uses:` key.
      const item = step[2] ? step[1].length : step[1].length - 2;
      const body = [];
      for (const next of lines.slice(index + 1)) {
        if (next.trim() !== "" && next.search(/\S/u) <= item) break;
        body.push(next);
      }
      // The input sits in the `with:` block, two levels below the list item.
      // Only the ci.yml job that owns a shared entry saves it.
      const shared = body.some((next) => /^ *shared-key: /u.test(next));
      const expected = shared ? "'false'" : (SAVE_IF.get(file) ?? "'false'");
      const input = `${" ".repeat(item + 4)}save-if: ${expected}`;
      assert.ok(body.includes(input), `${file}:${index + 1} needs ${input.trim()}`);
    });
    assert.equal(steps, workflow.split("uses: ./.github/actions/setup-rust").length - 1, file);
    // The training action saves the Rust and fixture caches unless the
    // caller passes `save-cache: 'false'`.
    const trainSteps = workflow
      .split(/^\s+- (?=name: |uses: )/mu)
      .filter((step) => /uses: \.\/\.github\/actions\/pgo-train\n/u.test(step));
    for (const step of trainSteps) {
      assert.match(step, /^\s+save-cache: 'false'$/mu, `${file} trains with a cache save`);
    }
  }
  // A parser that misses the triggers of a known file would skip it silently.
  for (const file of [
    "branch-coverage.yml",
    "ecosystem-full.yml",
    "oracle-seeds.yml",
    "pgo-release-profile.yml",
    "pgo-validate.yml",
    "release-validation.yml",
  ])
    assert.ok(checked.includes(file), file);
});

test("NAPI builds preserve the maintained native loader", () => {
  const packageJson = JSON.parse(readFileSync("crates/napi/package.json", "utf8"));
  for (const script of [packageJson.scripts.build, packageJson.scripts["build:debug"]]) {
    assert.match(script, /\bnapi build\b/u);
    assert.match(script, /--no-js\b/u);
  }

  for (const path of [
    ".github/workflows/ci.yml",
    ".github/workflows/release.yml",
    ".github/workflows/release-validation.yml",
  ]) {
    const commands = [...readWorkflow(path).matchAll(/\bnpx napi build[^\n]*/gu)].map(
      (match) => match[0],
    );
    assert.ok(commands.length > 0, `${path} must build the NAPI addon`);
    for (const command of commands) {
      assert.match(command, /--no-js\b/u, `${path}: ${command}`);
    }
  }
});

test("release runs the shipped musl binaries in Alpine before publication", () => {
  const workflow = readWorkflow(".github/workflows/release.yml");
  const job = indentedBlock(workflow, "musl-smoke", 2);
  const gate = indentedBlock(workflow, "release-verified", 2);
  const build = indentedBlock(workflow, "build", 2);
  const script = readFileSync("scripts/musl-smoke.sh", "utf8");
  const legs = Array.from(
    job.matchAll(/- target: (\S+)\n\s+npm_dir: (\S+)\n\s+os: (\S+)\n\s+platform: (\S+)/gu),
    (match) => match.slice(1),
  );

  assert.deepEqual(legs, [
    ["x86_64-unknown-linux-musl", "linux-x64-musl", "ubuntu-26.04", "linux/amd64"],
    ["aarch64-unknown-linux-musl", "linux-arm64-musl", "ubuntu-24.04-arm", "linux/arm64"],
  ]);
  for (const [target, npmDir] of legs) {
    assert.match(build, new RegExp(`target: ${target}\\n[\\s\\S]*?npm_dir: ${npmDir}\\n`, "u"));
  }
  assert.match(job, /^    if: \$\{\{ !inputs.auth_check \}\}$/mu);
  assert.match(job, /^    needs: build$/mu);
  assert.match(job, /^    runs-on: \$\{\{ matrix\.os \}\}$/mu);
  assert.match(job, /^    permissions:\n {6}contents: read\n {4}strategy:/mu);
  assert.doesNotMatch(job, /secrets\.|id-token|: write|environment:/u);
  assert.match(job, /persist-credentials: false/u);
  assert.match(job, /^ {6}ALPINE_IMAGE: alpine@sha256:[0-9a-f]{64}$/mu);
  assert.match(job, /# alpine:\d+\.\d+\.\d+, multi-arch index digest/u);
  assert.match(job, /name: unsigned-binaries-\$\{\{ matrix\.npm_dir \}\}/u);
  assert.match(job, /docker run --rm --network none --platform "\$FALLOW_PLATFORM"/u);
  assert.match(job, /\/smoke\/bin:ro/u);
  assert.match(job, /tests\/fixtures\/basic-project:\/smoke\/fixture:ro/u);
  assert.match(job, /"\$ALPINE_IMAGE" \\\n\s+sh \/smoke\/musl-smoke\.sh /u);
  assert.match(job, /jq -e 'type == "object"'/u);
  assert.match(job, /for report in dead-code dead-code-multicall similar-code-status; do/u);
  assert.doesNotMatch(
    job,
    /FALLOW_SMOKE_SKIP_MULTICALL/u,
    "release runs must test the multicall binary",
  );
  assert.doesNotMatch(job, /cargo |npm (?:ci|install)|pnpm/u);
  assert.match(gate, /needs: \[[^\]]*\bmusl-smoke\b[^\]]*\]/u);

  assert.match(script, /^#!\/bin\/sh$/mu);
  assert.doesNotMatch(script, /^#!\/.*bash/mu, "Alpine has no bash");
  for (const check of [
    /check_version "fallow" "fallow"/u,
    /check_analysis "fallow" "dead-code"/u,
    /check_version "fallow-mcp" "fallow-mcp"/u,
    /check_version "fallow-lsp" "fallow-lsp"/u,
    /check_version "fallow-multicall mcp-server" "fallow-mcp"/u,
    /check_version "fallow-multicall lsp-server" "fallow-lsp"/u,
    /^stage fallow-similar-code$/mu,
    /check_version "fallow-similar-code" "fallow-similar-code"/u,
    /^check_similar_code_status$/mu,
    /"\$work\/bin\/fallow-similar-code" status --json/u,
    /"model_ready":false/u,
    /dead-code --format json --quiet/u,
    /"\$status" -ne 0 \] && \[ "\$status" -ne 1 \]/u,
  ]) {
    assert.match(script, check);
  }
});

test("release runs Zed verification on macOS and Windows without credentials", () => {
  const workflow = readWorkflow(".github/workflows/release-validation.yml");
  const job = indentedBlock(workflow, "zed-verify", 2);

  assert.match(job, /os: \[macos-latest, windows-latest\]/);
  assert.match(job, /permissions:\n\s+contents: read/);
  assert.doesNotMatch(job, /id-token: write|contents: write|secrets\./);
  assert.match(job, /cargo test --manifest-path editors\/zed\/Cargo.toml/);
  assert.match(job, /cargo build --target wasm32-wasip2 --manifest-path editors\/zed\/Cargo.toml/);
  assert.match(job, /cargo fmt --check --manifest-path editors\/zed\/Cargo.toml/);
});

/** The `env` of the build step `name`, with the matrix values of the leg of `target`. */
const buildStepEnv = (build, name, target) => {
  const step = workflowSteps(build).find((text) => text.startsWith(`name: ${name}\n`));
  assert.ok(step, `missing step ${name}`);
  const entry = matrixEntry(build, target);
  const block = step.match(/^ {8}env:\n((?: {10}\S.*\n)+)/mu)?.[1] ?? "";
  return Object.fromEntries(
    Array.from(block.matchAll(/^ {10}(\w+): (.+)$/gmu), ([, variable, value]) => {
      const key = value.match(/^\$\{\{ matrix\.(\w+) \}\}$/u)?.[1];
      assert.ok(key, `${name} does not set ${variable} from the matrix`);
      const found = entry.match(new RegExp(`(?:^|\\n)\\s*${key}: (\\S+)(?:\\n|$)`, "u"));
      assert.ok(found, `the build matrix has no ${key}`);
      return [variable, found[1]];
    }),
  );
};

/** The binary names that the unix archive step of the release build packs. */
const archivedBinaries = (build) => {
  const name = "Package binaries (unix)";
  const env = buildStepEnv(build, name, "x86_64-unknown-linux-gnu");
  const tar = stepScript(build, "Package binaries \\(unix\\)").match(/tar czf "[^"]+" (.+)$/mu);
  assert.ok(tar, "the archive step runs no tar command");
  return tar[1].split(/\s+/u).map((word) => {
    const variable = word.match(/^"\$(\w+)"$/u)?.[1];
    if (!variable) return word;
    assert.ok(env[variable], `the archive step does not set ${variable} from the matrix`);
    return env[variable];
  });
};

/** The manifest directory and the package name of the Cargo package with bin `name`. */
const packageOfBinary = (name) => {
  const manifests = [
    ...readdirSync("crates").map((dir) => `crates/${dir}`),
    "tools/similar-code-sidecar",
  ].filter((dir) => existsSync(`${dir}/Cargo.toml`));
  for (const dir of manifests) {
    const manifest = readFileSync(`${dir}/Cargo.toml`, "utf8");
    if (!manifest.includes(`[[bin]]\nname = "${name}"\n`)) continue;
    return { dir, name: manifest.match(/^\[package\]\nname = "([^"]+)"/mu)[1] };
  }
  assert.fail(`no Cargo package has the bin ${name}`);
};

/** Fails unless the CLI binary of each unix leg of `build` is the multicall binary. */
const assertCliBinaryIsMulticall = (build) => {
  const names = workflowSteps(build).map((step) => step.match(/^(?:name|uses): (.+)$/mu)[1]);
  const copy = names.indexOf("Copy the multicall binary to the CLI binary");
  assert.notEqual(copy, -1, "a step copies the multicall binary to the CLI binary");
  for (const [index, step] of workflowSteps(build).entries()) {
    if (/\bcargo (?:zig)?build\b/u.test(step)) {
      assert.ok(index < copy, `${names[index]} must run before the copy`);
    } else if (index !== copy && /\$\{?FALLOW_BINARY\b/u.test(step)) {
      assert.ok(index > copy, `${names[index]} must read the copy`);
    }
  }
  assert.doesNotMatch(
    workflowSteps(build)[copy],
    /^ {8}(?:if|continue-on-error):/mu,
    "every leg copies the binary",
  );

  // The Windows legs run the same copy step, so the matrix of each leg must
  // give it the multicall binary as the source and the CLI binary as the target.
  for (const entry of matrixEntries(build)) {
    const target = entry.match(/target: (\S+)/u)[1];
    const exe = target.includes("windows") ? ".exe" : "";
    assert.deepEqual(
      buildStepEnv(build, "Copy the multicall binary to the CLI binary", target),
      {
        FALLOW_BINARY: `fallow${exe}`,
        FALLOW_MULTICALL_BINARY: `fallow-multicall${exe}`,
        FALLOW_TARGET: target,
      },
      `the copy of ${target}`,
    );
  }

  const target = "x86_64-unknown-linux-gnu";
  const platform = "linux-x64-gnu";
  const cwd = mkdtempSync(join(tmpdir(), "release-cli-binary-"));
  try {
    const release = join(cwd, "target", target, "release");
    mkdirSync(release, { recursive: true });
    for (const name of ["fallow-multicall", "fallow-lsp", "fallow-mcp", "fallow-similar-code"]) {
      writeFileSync(join(release, name), `bytes of ${name}`);
    }
    // A hard link to a Cargo output, as an older build leaves it.
    writeFileSync(join(release, "older-cli"), "bytes of an older CLI");
    linkSync(join(release, "older-cli"), join(release, "fallow"));
    for (const name of [
      "Copy the multicall binary to the CLI binary",
      "Package binaries (unix)",
      "Rename CLI, LSP, MCP, and multicall binaries with target identifier (unix)",
    ]) {
      const script = stepScript(build, escapeRegExp(name));
      const run = runProcess("bash", ["-e", "-c", script], {
        cwd,
        encoding: "utf8",
        env: { PATH: process.env.PATH, ...buildStepEnv(build, name, target) },
      });
      assert.equal(run.status, 0, run.stderr);
    }
    const unpacked = join(cwd, "unpacked");
    mkdirSync(unpacked);
    const tar = runProcess("tar", ["xzf", `fallow-${target}.tar.gz`, "-C", unpacked], { cwd });
    assert.equal(tar.status, 0);
    assert.deepEqual(readdirSync(unpacked).toSorted(), [
      "fallow",
      "fallow-lsp",
      "fallow-mcp",
      "fallow-similar-code",
    ]);
    const bytes = (...path) => readFileSync(join(cwd, ...path), "utf8");
    assert.equal(bytes("unpacked", "fallow"), "bytes of fallow-multicall");
    assert.equal(bytes(`fallow-${platform}`), "bytes of fallow-multicall");
    assert.equal(bytes(`fallow-multicall-${platform}`), "bytes of fallow-multicall");
    assert.equal(bytes(`fallow-lsp-${platform}`), "bytes of fallow-lsp");
    assert.equal(readFileSync(join(release, "older-cli"), "utf8"), "bytes of an older CLI");
  } finally {
    rmSync(cwd, { recursive: true, force: true });
  }
};

test("the release CLI binary in the archive and the asset is the multicall binary", () => {
  const build = indentedBlock(readWorkflow(".github/workflows/release.yml"), "build", 2);
  assertCliBinaryIsMulticall(build);

  const step = workflowSteps(build).find((text) =>
    text.startsWith("name: Copy the multicall binary to the CLI binary\n"),
  );
  for (const [from, to] of [
    ["matrix.multicall_binary", "matrix.lsp_binary"],
    ["matrix.binary", "matrix.mcp_binary"],
    ['cp "$FALLOW_MULTICALL_BINARY" "$FALLOW_BINARY"', 'cp fallow-lsp "$FALLOW_BINARY"'],
    ['cp "$FALLOW_MULTICALL_BINARY" "$FALLOW_BINARY"', 'cp "$FALLOW_MULTICALL_BINARY" other'],
  ]) {
    const mutated = build.replace(step, () => step.replace(from, () => to));
    assert.notEqual(mutated, build, `${from} is in the copy step`);
    assert.throws(() => assertCliBinaryIsMulticall(mutated), assert.AssertionError, to);
  }
});

test("the crate publish loop retries each crates.io server error and reads the index first", () => {
  const job = indentedBlock(readWorkflow(".github/workflows/release.yml"), "publish-crates", 2);
  const script = stepScript(job, "Publish crates to crates.io");
  // The loop finds the final error by its plain `error:` prefix.
  const step = workflowSteps(job).find((s) => s.startsWith("name: Publish crates to crates.io\n"));
  assert.match(step, /^ {10}CARGO_TERM_COLOR: never$/mu);
  const cwd = mkdtempSync(join(tmpdir(), "release-publish-crates-"));
  const serverError = (status, detail = "text") =>
    `error: failed to publish fallow-io v1.2.3 to registry at https://crates.io\n\nCaused by:\n  the remote server responded with an error (status ${status}): ${detail}`;
  // `cargo` fails for fallow-io until it ran `failures` times. `curl` answers
  // with the index lines of `index`, or fails when `index` is null.
  const publish = ({ error, failures, index = ["1.2.2"] }) => {
    const log = join(cwd, "log");
    writeFileSync(log, "");
    writeFileSync(join(cwd, "error"), error);
    writeFileSync(
      join(cwd, "index"),
      (index ?? []).map((vers) => `${JSON.stringify({ name: "fallow-io", vers })}\n`).join(""),
    );
    const run = runProcess("bash", ["--noprofile", "--norc", "-eo", "pipefail", "-c", script], {
      cwd,
      encoding: "utf8",
      env: {
        PATH: `${join(cwd, "bin")}:${process.env.PATH}`,
        RELEASE_TAG: "v1.2.3",
        STUB_DIR: cwd,
        STUB_FAILURES: String(failures),
        STUB_INDEX: index === null ? "fail" : "ok",
      },
    });
    const calls = readFileSync(log, "utf8").trim().split("\n");
    const first = calls.findIndex((call) => call.startsWith("cargo publish -p fallow-io "));
    const next = calls.findIndex((call) => call.startsWith("cargo publish -p fallow-process "));
    // The last call before the next crate is the settle delay of the loop.
    const own = next === -1 ? calls.slice(first) : calls.slice(first, next - 1);
    return {
      status: run.status,
      output: run.stdout,
      attempts: own.filter((call) => call.startsWith("cargo ")).length,
      delays: own.filter((call) => call.startsWith("sleep ")).map((call) => call.slice(6)),
      indexReads: own.filter((call) => call.startsWith("curl ")),
      reachedNext: next !== -1,
      reachedLast: calls.at(-1).includes("packaging/crates-io/fallow/Cargo.toml"),
    };
  };
  try {
    mkdirSync(join(cwd, "bin"));
    const stubs = {
      cargo: `echo "cargo $*" >> "$STUB_DIR/log"
case "$*" in
  "publish -p fallow-io "*)
    [ "$(grep -c '^cargo publish -p fallow-io ' "$STUB_DIR/log")" -gt "$STUB_FAILURES" ] && exit 0
    cat "$STUB_DIR/error" >&2
    exit 101 ;;
esac`,
      curl: `echo "curl $*" >> "$STUB_DIR/log"
[ "$STUB_INDEX" = ok ] || exit 22
cat "$STUB_DIR/index"`,
      sleep: `echo "sleep $*" >> "$STUB_DIR/log"`,
    };
    for (const [name, body] of Object.entries(stubs)) {
      writeFileSync(join(cwd, "bin", name), `#!/usr/bin/env bash\n${body}\n`, { mode: 0o755 });
    }

    const once = publish({ error: serverError("500 Internal Server Error"), failures: 1 });
    assert.equal(once.status, 0, once.output);
    assert.equal(once.attempts, 2);
    assert.deepEqual(once.delays, ["30"]);
    assert.equal(once.indexReads.length, 1);
    assert.match(once.indexReads[0], / https:\/\/index\.crates\.io\/fa\/ll\/fallow-io$/u);
    assert.ok(once.reachedLast, "the loop publishes every crate");

    const stored = publish({
      error: serverError("503 Service Unavailable"),
      failures: 1,
      index: ["1.2.2", "1.2.3"],
    });
    assert.equal(stored.status, 0, stored.output);
    assert.equal(stored.attempts, 1, "a version in the index counts as published");
    assert.ok(stored.reachedLast);

    const unread = publish({
      error:
        "error: failed to publish fallow-io v1.2.3\n\nCaused by:\n  failed to get a 200 OK response, got 502\n  headers:",
      failures: 1,
      index: null,
    });
    assert.equal(unread.status, 0, unread.output);
    assert.equal(unread.attempts, 2, "a failed index read does not count as published");

    for (const status of [
      "500 Internal Server Error",
      "502 Bad Gateway",
      "503 Service Unavailable",
      "504 Gateway Timeout",
      "520",
    ]) {
      const always = publish({ error: serverError(status), failures: 99 });
      assert.equal(always.status, 1);
      assert.equal(always.attempts, 20, status);
      assert.deepEqual(always.delays, Array(19).fill("30"), status);
      assert.equal(always.indexReads.length, 19, "each retry reads the index first");
      assert.equal(always.reachedNext, false, "the loop stops at the failed crate");
    }

    const indexError = publish({
      error:
        "error: failed to query the index\n\nCaused by:\n  failed to get successful HTTP response from `https://index.crates.io/config.json` (192.0.2.1), got 503\nbody:",
      failures: 5,
    });
    assert.equal(indexError.status, 0, indexError.output);
    assert.equal(indexError.attempts, 6, "a server error of the index is retried too");

    const refused = publish({
      error: `Packaged 503 files, 1.0MiB\n${serverError("403 Forbidden")}`,
      failures: 99,
    });
    assert.equal(refused.status, 1);
    assert.equal(refused.attempts, 1, "another error fails at once");

    // Cargo recovers from the index error itself. Only its final error counts.
    const recovered = publish({
      error: `warning: spurious network error (3 tries remaining): failed to get successful HTTP response from \`https://index.crates.io/fa/ll/fallow-io\` (192.0.2.1), got 500\nbody:\nindex down\n${serverError("403 Forbidden")}`,
      failures: 99,
    });
    assert.equal(recovered.status, 1);
    assert.equal(recovered.attempts, 1, "a recovered request does not make the error transient");
    assert.match(recovered.output, /spurious network error/u, "the log keeps the full output");

    const killed = publish({ error: "warning: request timed out", failures: 99 });
    assert.equal(killed.status, 1);
    assert.equal(killed.attempts, 1, "an output without an error line is not transient");

    const lag = publish({
      error:
        "error: failed to prepare local package for uploading\n\nCaused by:\n  failed to select a version for the requirement `fallow-types`",
      failures: 6,
    });
    assert.equal(lag.status, 0, lag.output);
    assert.equal(lag.attempts, 7, "the index lag is retried without an index read");
    assert.equal(lag.indexReads.length, 0);

    const alreadyUploaded = serverError(
      "400 Bad Request",
      "crate version `1.2.3` is already uploaded",
    );
    const uploaded = publish({ error: alreadyUploaded, failures: 99, index: ["1.2.3"] });
    assert.equal(uploaded.status, 0, uploaded.output);
    assert.equal(uploaded.attempts, 1);
    assert.equal(uploaded.indexReads.length, 1, "the index confirms the version");

    // crates.io has the version, but the index lags or cannot be read.
    for (const index of [["1.2.2"], null]) {
      const unconfirmed = publish({ error: alreadyUploaded, failures: 99, index });
      assert.equal(unconfirmed.status, 1, "an unconfirmed version is not published");
      assert.equal(unconfirmed.attempts, 20);
    }

    const storage = serverError(
      "500 Internal Server Error",
      "storage error: object already exists",
    );
    const objectExists = publish({ error: storage, failures: 99 });
    assert.equal(objectExists.status, 1, "a failed publish does not count as published");
    assert.equal(objectExists.attempts, 20);
    assert.equal(publish({ error: storage, failures: 2 }).attempts, 3);

    const conflict = publish({
      error: serverError("409 Conflict", "object already exists"),
      failures: 99,
    });
    assert.equal(conflict.status, 1);
    assert.equal(conflict.attempts, 1, "only the crates.io text for a stored version is retried");
  } finally {
    rmSync(cwd, { recursive: true, force: true });
  }
});

test("release SBOMs cover every binary of the target archive and only its crates", () => {
  const workflow = readWorkflow(".github/workflows/release.yml");
  const sbom = indentedBlock(workflow, "sbom", 2);
  const script = stepScript(sbom, "Generate SBOM");

  assert.match(sbom, /permissions:\n\s+contents: read/);
  assert.match(sbom, /actions\/setup-node@[0-9a-f]{40}/);
  assert.match(script, /^set -euo pipefail\n/u);

  const shipped = archivedBinaries(indentedBlock(workflow, "build", 2));
  assert.deepEqual(
    shipped.toSorted(),
    ["fallow", "fallow-lsp", "fallow-mcp", "fallow-similar-code"],
    "the archive ships these binaries",
  );
  // The `fallow` file of the archive is a copy of the multicall binary.
  const shippedBins = shipped.map((name) => (name === "fallow" ? "fallow-multicall" : name));
  const bins = Array.from(script.matchAll(/--bin (\S+)/gu), (match) => match[1]);
  assert.deepEqual(bins.toSorted(), shippedBins.toSorted(), "the SBOM keeps the shipped bins only");

  const trees = script.match(/cargo tree [^>]+/gu) ?? [];
  for (const tree of trees) {
    assert.match(tree, /--target "\$FALLOW_TARGET" -e normal,build/u);
    assert.match(tree, /--locked/u);
  }
  const sidecar = script.match(/^sidecar=(\S+)$/mu)?.[1];
  for (const binary of shippedBins) {
    const pkg = packageOfBinary(binary);
    assert.ok(
      script.includes(`"${pkg.dir}/fallow-\${FALLOW_TARGET}.cdx.json"`),
      `the merge reads the SBOM of ${pkg.name}`,
    );
    if (sidecar === `${pkg.dir}/Cargo.toml`) {
      assert.ok(
        trees.some((tree) => tree.includes('--manifest-path "$sidecar"')),
        `a cargo tree covers ${pkg.name}`,
      );
      assert.match(
        script,
        /for manifest in [^\n]*"\$sidecar"; do\n\s+cargo cyclonedx --manifest-path "\$manifest"/u,
      );
    } else {
      assert.ok(
        trees.some((tree) => new RegExp(`-p ${pkg.name}(?![\\w-])`, "u").test(tree)),
        `a cargo tree covers ${pkg.name}`,
      );
    }
  }

  // The merge writes the file that the job uploads, and every tree feeds it.
  const out = '"sbom/fallow-${FALLOW_TARGET}.cdx.json"';
  assert.match(script, /mkdir sbom\nnode \.github\/scripts\/filter-sbom\.mjs/u);
  assert.ok(script.includes(`--out ${out}`), "the merge writes the uploaded SBOM");
  assert.ok(sbom.includes("path: sbom/fallow-${{ matrix.target }}.cdx.json"));
  const treeFiles = Array.from(script.matchAll(/> "(\$RUNNER_TEMP\/[^"]+)"/gu), (m) => m[1]);
  assert.equal(treeFiles.length, trees.length);
  for (const file of treeFiles) {
    assert.ok(script.includes(`--tree "${file}"`), `the merge reads ${file}`);
  }
});

test("release publication waits for the aggregate verification gate", () => {
  const workflow = readWorkflow(".github/workflows/release.yml");
  const context = indentedBlock(workflow, "release-context", 2);
  const build = indentedBlock(workflow, "build", 2);
  const validate = indentedBlock(workflow, "validate", 2);
  const similarCodeConformance = indentedBlock(workflow, "similar-code-conformance", 2);
  const gate = indentedBlock(workflow, "release-verified", 2);
  const publishCrates = indentedBlock(workflow, "publish-crates", 2);
  const releaseAssets = indentedBlock(workflow, "release-assets", 2);
  const releaseReady = indentedBlock(workflow, "release-ready", 2);
  const npmPublish = indentedBlock(workflow, "npm-publish", 2);
  const vscodePrep = indentedBlock(workflow, "vscode-prep", 2);
  const vscodeHostSmoke = indentedBlock(workflow, "vscode-host-smoke", 2);
  const vscodeMarketplace = indentedBlock(workflow, "vscode-publish-marketplace", 2);
  const vscodeOpenVsx = indentedBlock(workflow, "vscode-publish-open-vsx", 2);
  const vscodePublicVerify = indentedBlock(workflow, "vscode-public-verify", 2);
  const vscodePackage = JSON.parse(readFileSync("editors/vscode/package.json", "utf8"));

  assert.match(context, /permissions:\n\s+contents: read/);
  assert.doesNotMatch(context, /^\s+\w+: write$/mu);
  // `administration` is not a grantable GITHUB_TOKEN scope; declaring it makes
  // the workflow unparseable and every dispatch fails with HTTP 422.
  assert.doesNotMatch(workflow, /^\s+administration:/mu);
  assert.match(build, /needs: \[release-context, pgo-profile, pgo-profile-cross\]/);
  assert.match(validate, /needs: release-context/);
  assert.match(similarCodeConformance, /needs: \[build, sign\]/);
  assert.match(similarCodeConformance, /permissions:\n\s+contents: read/);
  assert.doesNotMatch(similarCodeConformance, /id-token: write|contents: write/);
  // The macOS binaries link Apple Accelerate, a separate numeric path from the
  // Linux binary, so each one runs the conformance check on its own platform.
  const conformanceLegs = Array.from(
    similarCodeConformance.matchAll(/^\s+- npm_dir: (\S+)\n\s+os: (\S+)$/gmu),
    (match) => `${match[1]}@${match[2]}`,
  );
  assert.deepEqual(conformanceLegs.toSorted(), [
    "darwin-arm64@macos-latest",
    "darwin-x64@macos-15-intel",
    "linux-x64-gnu@ubuntu-26.04",
  ]);
  assert.match(similarCodeConformance, /runs-on: \$\{\{ matrix\.os \}\}/u);
  assert.match(similarCodeConformance, /name: fallow-similar-code-\$\{\{ matrix\.npm_dir \}\}/u);
  assert.doesNotMatch(similarCodeConformance, /stat --format/u);
  assert.match(similarCodeConformance, /verify-binary\.mjs/);
  assert.match(similarCodeConformance, /release_binary_max_bytes/);
  // The dependency audit lives in release validation, which `validate` calls.
  assert.match(validate, /uses: \.\/\.github\/workflows\/release-validation\.yml/u);
  assert.doesNotMatch(similarCodeConformance, /cargo audit|cargo deny|cargo-audit|cargo-deny/u);
  const sidecarAuditJob = indentedBlock(
    readWorkflow(".github/workflows/release-validation.yml"),
    "similar-code-audit",
    2,
  );
  assert.match(sidecarAuditJob, /permissions:\n\s+contents: read/u);
  assert.match(sidecarAuditJob, /persist-credentials: false/u);
  assert.doesNotMatch(sidecarAuditJob, /id-token: write|contents: write|secrets\./u);
  assert.match(sidecarAuditJob, /check-similar-code-sidecar-audit\.mjs/);
  const sidecarAudit = /cargo audit \\\n((?:\s+--[^\n]+\n)+)/u.exec(sidecarAuditJob);
  assert.ok(sidecarAudit, "release validation must run cargo audit for the sidecar");
  assert.match(sidecarAudit[1], /--file tools\/similar-code-sidecar\/Cargo\.lock/u);
  assert.match(sidecarAudit[1], /--deny unmaintained/u);
  assert.deepEqual(
    [...sidecarAudit[1].matchAll(/--ignore (\S+)/gu)].map((match) => match[1]),
    ["RUSTSEC-2024-0436"],
  );
  assert.match(
    sidecarAuditJob,
    /cargo deny[\s\S]*tools\/similar-code-sidecar\/Cargo\.toml[\s\S]*check licenses/u,
  );
  assert.match(similarCodeConformance, /semantic-clone-candle-conformance\.mjs/);
  assert.match(
    gate,
    /needs: \[release-ci, build, build-napi, sign, validate, similar-code-conformance, musl-smoke, type-aware-bundle-sign\]/,
  );
  assert.match(gate, /permissions: \{\}/);
  assert.match(
    publishCrates,
    /needs: \[release-context, release-verified, release-assets, release-approval\]/,
  );
  assert.match(releaseAssets, /needs: \[release-verified, vscode-prep, vscode-host-smoke, sbom\]/);
  assert.match(releaseAssets, /permissions:\n\s+contents: read/);
  assert.match(releaseAssets, /pattern: fallow-\*/);
  assert.match(
    npmPublish,
    /needs: \[release-context, npm-prep, release-assets, release-approval\]/,
  );
  assert.match(vscodePrep, /package:variants --/);
  assert.match(vscodePrep, /fallow-vscode-targets/);
  assert.match(vscodePrep, /targets=\(\s+universal/su);
  assert.match(vscodePrep, /inventory\.json SHA256SUMS/);
  assert.match(vscodePrep, /\.entries\[\].*\.targetPlatform/su);
  assert.match(vscodeHostSmoke, /needs: vscode-prep/);
  assert.match(vscodeHostSmoke, /linux-x64[\s\S]*win32-x64[\s\S]*darwin-x64/u);
  assert.match(vscodeHostSmoke, /name: fallow-vscode-targets/);
  assert.match(vscodeHostSmoke, /name: fallow-cli-\$\{\{ matrix\.npm_dir \}\}/);
  assert.match(vscodeHostSmoke, /name: fallow-lsp-\$\{\{ matrix\.npm_dir \}\}/);
  assert.match(vscodeHostSmoke, /fallow-vscode-\$version-\$FALLOW_VSIX_TARGET\.vsix/);
  assert.match(vscodeHostSmoke, /verify:vsix[\s\S]*--target[\s\S]*--version/u);
  assert.match(vscodeHostSmoke, /FALLOW_EXTENSION_PATH=/);
  assert.match(vscodeHostSmoke, /FALLOW_BIN=/);
  assert.match(vscodeHostSmoke, /FALLOW_LSP_BIN=/);
  assert.match(vscodeHostSmoke, /chmod \+x/);
  assert.match(vscodeHostSmoke, /unzip -q/);
  assert.match(vscodeHostSmoke, /test:integration:real/);
  assert.match(vscodeHostSmoke, /persist-credentials: false/);
  assert.doesNotMatch(vscodeHostSmoke, /secrets\.|cargo (?:build|install)/u);

  for (const [job, registry, cli, pin, secret, otherSecret] of [
    [
      vscodeMarketplace,
      "VS Code Marketplace",
      "@vscode/vsce",
      vscodePackage.devDependencies["@vscode/vsce"],
      "VSCE_PAT",
      "OVSX_PAT",
    ],
    [vscodeOpenVsx, "Open VSX", "ovsx", vscodePackage.devDependencies.ovsx, "OVSX_PAT", "VSCE_PAT"],
  ]) {
    assert.match(
      job,
      /needs: \[release-context, vscode-prep, vscode-host-smoke, release-assets, npm-prep, npm-root-approved, release-approval\]/,
      registry,
    );
    assert.match(job, /permissions:\n\s+contents: read/, registry);
    const directory = cli === "ovsx" ? "open-vsx" : "marketplace";
    const publisher = JSON.parse(
      readFileSync(`.github/publishers/${directory}/package.json`, "utf8"),
    );
    assert.equal(publisher.dependencies[cli], pin, registry);
    assert.match(job, /npm ci[^\n]+--ignore-scripts --no-audit --no-fund/u, registry);
    assert.match(job, new RegExp(`secrets\\.${secret}`, "u"), registry);
    assert.doesNotMatch(job, new RegExp(`secrets\\.${otherSecret}`, "u"), registry);
    assert.doesNotMatch(job, /pnpm|npm install|\bbuild\b/u, registry);
    assert.doesNotMatch(job, /continue-on-error/u, registry);
    assert.match(job, /\.entries\[\]\.file/u, registry);
    assert.match(job, /--skip-duplicate/u, registry);
    assert.match(job, /failed=1[\s\S]*exit "\$failed"/u, registry);
    assert.match(job, /delays=\(20 40 60 90 120\)/u, registry);
    assert.match(
      job,
      /while \[ "\$\{#pending\[@\]\}" -ne 0 \]; do[\s\S]*--skip-duplicate; then\n\s+remaining\+=\("\$file"\)/u,
      registry,
    );
    assert.match(
      job,
      /if \[ "\$pass" -gt "\$\{#delays\[@\]\}" \]; then\n\s+for file in "\$\{remaining\[@\]\}"; do\n\s+echo "::error::/u,
      registry,
    );
    assert.match(
      job,
      /echo "::warning::[^\n]*\$\{remaining\[\*\]\}[^\n]*"\n\s+sleep "\$delay"/u,
      registry,
    );
    assert.match(job, /^ {4}timeout-minutes: 60$/mu, registry);
  }

  assert.match(
    vscodePublicVerify,
    /needs: \[release-context, vscode-prep, vscode-publish-marketplace, vscode-publish-open-vsx\]/,
  );
  assert.match(vscodePublicVerify, /persist-credentials: false/);
  assert.match(vscodePublicVerify, /timeout-minutes: 45/);
  assert.match(vscodePublicVerify, /node scripts\/vscode-public-verify\.mjs --artifact-dir/);
  assert.doesNotMatch(vscodePublicVerify, /secrets\.|_PAT|npm install|pnpm install/u);
  assert.match(
    releaseReady,
    /needs: \[release-context, publish-crates, npm-publish, npm-root-approved, npm-candidate-tags, mcp-registry-publish, vscode-publish-marketplace, vscode-publish-open-vsx, vscode-public-verify, release-assets\]/,
  );
  assert.match(releaseReady, /permissions:\n\s+contents: read/);
  assert.match(releaseReady, /Release tag .* appeared before the release workflow completed/u);
});

test("release retries the public fallow tarball download while the CDN catches up", () => {
  const workflow = readWorkflow(".github/workflows/release.yml");
  const sites = workflow.match(/^\s+tarball_url=\$\(/gmu) ?? [];
  const downloads = workflow.match(/^\s+curl\b[^\n]*tarball_url[^\n]*$/gmu) ?? [];

  assert.ok(sites.length >= 1, "release.yml must download the public fallow tarball");
  assert.equal(downloads.length, sites.length, "each tarball URL needs exactly one curl download");
  for (const download of downloads) {
    assert.match(
      download,
      /\bcurl -fsSL /u,
      "the download must fail on HTTP errors and follow the CDN redirect",
    );
    assert.match(
      download,
      /--max-time [1-9]\d* --retry [1-9]\d* --retry-delay [1-9]\d* --retry-all-errors/u,
      "a fresh npm version can answer 404 from the CDN for some minutes",
    );
  }
});

test("release stages the fallow npm root for maintainer approval", () => {
  const workflow = readWorkflow(".github/workflows/release.yml");
  const npmPublish = indentedBlock(workflow, "npm-publish", 2);
  const security = readFileSync("docs/development/release-security.md", "utf8");
  const stageCalls = npmPublish.match(/^\s+stage_output=\$\(.*npm stage publish /gmu) ?? [];
  const stagedBranch = npmPublish.indexOf('if is_staged_name "$name"; then');
  const directPublish = npmPublish.indexOf('if ! publish_with_retry "$file"');

  assert.match(npmPublish, /^\s+STAGED_NAMES=\("fallow"\)$/mu);
  assert.equal(stageCalls.length, 1, "npm-publish must make exactly one stage call");
  assert.match(
    npmPublish,
    /NODE_AUTH_TOKEN="" npm stage publish "\$DEFERRED_FILE" --access public --provenance --ignore-scripts "\$\{TAG_ARGS\[@\]\}" 2>&1/u,
  );
  assert.notEqual(stagedBranch, -1, "staged names must branch before the direct publish");
  assert.ok(stagedBranch < directPublish, "a staged name must never reach npm publish");
  assert.match(
    npmPublish.slice(stagedBranch, directPublish),
    /index=\$\(\(index \+ 1\)\)\n\s+continue\n\s+fi\n\s*$/u,
    "the staged branch must end by skipping the direct publish",
  );
  assert.match(npmPublish, /grep -q '\^npm error code E409\$'/u);
  assert.match(npmPublish, /node-version: '26\.15\.1'/u);
  assert.match(npmPublish, /run: test "\$\(npm --version\)" = 11\.21\.3/u);
  assert.doesNotMatch(npmPublish, /npm install -g/u);
  assert.match(security, /Stage the `fallow` npm root, never publish it from the workflow/u);
  assert.match(security, /exactly one `npm stage publish` call/u);
});

test("npm publish retries a Sigstore 409 and stages the root last", () => {
  const workflow = readWorkflow(".github/workflows/release.yml");
  const npmPublish = indentedBlock(workflow, "npm-publish", 2);
  const retry = npmPublish.slice(
    npmPublish.indexOf("publish_with_retry() {"),
    npmPublish.indexOf('DEFERRED_FILE=""'),
  );
  const loopEnd = npmPublish.indexOf("done < tarballs/manifest.tsv");
  const failExit = npmPublish.indexOf('if [ "$FAILED" -eq 1 ]; then', loopEnd);
  const stageCall = npmPublish.indexOf("npm stage publish");

  assert.match(retry, /TLOG_CREATE_ENTRY_ERROR/u, "the retry must match the tlog error code");
  assert.match(retry, /grep -qF '\(409\)'/u, "the retry must require the 409 status");
  assert.match(npmPublish, /^\s+TLOG_RETRY_DELAYS=\(20 40\)$/mu, "at most 2 retries");
  assert.match(retry, /npm view "\$name@\$version" version/u, "check npm before a retry");
  assert.match(retry, /Rerun the failed job/u, "the final error must name the recovery");
  assert.ok(loopEnd !== -1 && failExit > loopEnd, "failure exit must follow the publish loop");
  assert.ok(stageCall > failExit, "the root must be staged only after the failure check");
  assert.match(
    npmPublish.slice(failExit, stageCall),
    /\bexit 1\b/u,
    "a failed package must stop the job before the root is staged",
  );
  assert.match(
    retry,
    /if ! grep -q 'TLOG_CREATE_ENTRY_ERROR' <<<"\$output" \|\| ! grep -qF '\(409\)' <<<"\$output"; then\n\s+return 1/u,
    "the retry must stop unless the output has both the error code and the 409 status",
  );
  assert.equal(
    npmPublish.slice(0, loopEnd).includes("npm stage publish"),
    false,
    "the publish loop must not stage the root",
  );
});

const WAIT_STEP = "Wait until fallow@version is public with the staged bytes";

/** Returns the shell body of the public root wait step of a job. */
const waitStepBody = (job) => {
  const start = job.indexOf(`- name: ${WAIT_STEP}`);
  if (start === -1) return null;
  const step = job.slice(start).split(/\n {6}- |\n\n/u)[0];
  return /run: \|\n([\s\S]*)$/u.exec(step)?.[1].trimEnd() ?? null;
};

test("release publishes no VSIX before the approved fallow root is public", () => {
  const workflow = readWorkflow(".github/workflows/release.yml");
  const npmPublish = indentedBlock(workflow, "npm-publish", 2);
  const gate = indentedBlock(workflow, "npm-root-approved", 2);
  const marketplace = indentedBlock(workflow, "vscode-publish-marketplace", 2);
  const openVsx = indentedBlock(workflow, "vscode-publish-open-vsx", 2);
  const security = readFileSync("docs/development/release-security.md", "utf8");
  const procedure = readFileSync("docs/development/release-procedure.md", "utf8");

  assert.match(npmPublish, /^\s+id: publish$/mu);
  assert.match(npmPublish, /fallow_sha256: \$\{\{ steps\.publish\.outputs\.fallow_sha256 \}\}/u);
  assert.match(npmPublish, /echo "fallow_sha256=\$digest" >> "\$GITHUB_OUTPUT"/u);
  // A rerun after the stage approval finds the root public and skips it.
  // The digest must still reach the gate, or the wait fails with an empty
  // expected sha256 and no rerun can recover the run (v3.38.0).
  const digestOutput = npmPublish.indexOf('echo "fallow_sha256=$digest" >> "$GITHUB_OUTPUT"');
  const publishedSkip = npmPublish.indexOf("Already published, skipping");
  assert.notEqual(publishedSkip, -1, "npm-publish must skip a published tarball");
  assert.ok(
    digestOutput < publishedSkip,
    "npm-publish must write the root digest before it skips a published tarball",
  );
  assert.match(gate, /^\s+needs: npm-publish$/mu);
  assert.match(gate, /permissions:\n\s+contents: read/u);
  assert.doesNotMatch(gate, /^\s+environment:|secrets\.|id-token: write|actions\/checkout/mu);
  assert.match(gate, /EXPECTED_SHA256: \$\{\{ needs\.npm-publish\.outputs\.fallow_sha256 \}\}/u);
  assert.match(gate, /curl -fsS[^\n]*"\$\{REGISTRY\}\/fallow\/\$\{VERSION\}"/u);
  assert.match(gate, /sha256sum fallow-public\.tgz/u);
  assert.match(gate, /"\$actual_sha256" != "\$EXPECTED_SHA256"/u);
  assert.match(gate, /rerun the failed jobs of this run/u);
  assert.match(gate, /^\s+timeout-minutes: 360$/mu);
  assert.match(gate, /WAIT_MINUTES: '3[0-5][0-9]'/u);
  const releaseReady = indentedBlock(workflow, "release-ready", 2);
  assert.match(releaseReady, /needs: \[[^\]]*\bnpm-root-approved\b[^\]]*\]/u);
  const gateWait = waitStepBody(gate);
  assert.ok(gateWait, "npm-root-approved must run the public root wait");
  assert.doesNotMatch(gateWait, /Waiting for the maintainer/u, "the wait body stays neutral");
  const announce = gate.indexOf("- name: Ask for the npm approval of the staged fallow root");
  assert.ok(announce !== -1 && announce < gate.indexOf(`- name: ${WAIT_STEP}`));
  assert.match(gate.slice(announce), /Verify the stage against sha256/u);
  for (const publisher of [marketplace, openVsx]) {
    // npm-root-approved is the only job that waits for the npm approval. The
    // publishers need it, so they hold no runner while the approval is
    // pending. Each publisher still checks the public bytes itself before it
    // uploads anything, with a short bound instead of a long poll.
    assert.match(
      publisher,
      /needs: \[release-context, vscode-prep, vscode-host-smoke, release-assets, npm-prep, npm-root-approved, release-approval\]/u,
    );
    assert.doesNotMatch(publisher, /needs: \[[^\]]*\bnpm-publish\b/u);
    assert.match(publisher, /^ {4}timeout-minutes: 60$/mu);
    assert.equal(waitStepBody(publisher), gateWait, "publishers reuse the exact wait logic");
    const steps = publisher.split(/^ {6}- /mu).slice(1);
    const waitIndex = steps.findIndex((step) => step.startsWith(`name: ${WAIT_STEP}`));
    assert.ok(waitIndex > 0, "a publisher must wait for the approved root");
    for (const [index, step] of steps.entries()) {
      if (index >= waitIndex) break;
      assert.doesNotMatch(step, /secrets\.|_PAT|azure\/login|actions\/checkout|npm ci/u, step);
    }
    const digest = steps.slice(0, waitIndex).join("");
    assert.match(digest, /name: npm-tarballs/u);
    assert.match(digest, /sha256sum "\$NPM_TARBALLS\/20-cli-root\/fallow-\$\{VERSION\}\.tgz"/u);
    assert.match(digest, /EXPECTED_SHA256=\$digest" >> "\$GITHUB_ENV"/u);
    assert.match(steps[waitIndex], /WAIT_MINUTES: '[1-9]'/u);
  }
  assert.match(security, /Publish no VSIX before the approved `fallow` root is public/u);
  assert.match(security, /`npm-root-approved` is the only job that waits/u);
  assert.match(procedure, /Wait for the approved fallow root/u);
  assert.match(procedure, /Do this right after\s+`release-ready` without other work in between/u);
});

test("release publishes server.json to the MCP Registry after the approved root", () => {
  const workflow = readWorkflow(".github/workflows/release.yml");
  const job = indentedBlock(workflow, "mcp-registry-publish", 2);
  const card = JSON.parse(readFileSync("server.json", "utf8"));
  const security = readFileSync("docs/development/release-security.md", "utf8");
  const procedure = readFileSync("docs/development/release-procedure.md", "utf8");
  const steps = job.split(/^ {6}- /mu).slice(1);
  const install = steps.find((step) => step.startsWith("name: Install the pinned mcp-publisher"));
  const publish = steps.find((step) =>
    step.startsWith("name: Publish server.json to the MCP Registry"),
  );

  // The registry reads the public npm package and requires its mcpName, so
  // the job must start only after the approved fallow root is public.
  assert.match(job, /^ {4}needs: \[release-context, npm-root-approved, release-approval\]$/mu);
  assert.match(job, /^ {4}environment: release$/mu);
  assert.match(
    job,
    /permissions:\n(?:\s+#[^\n]*\n)*\s+contents: read\n(?:\s+#[^\n]*\n)*\s+id-token: write\n {4}env:/u,
  );
  assert.doesNotMatch(job, /secrets\.|^\s+(?!id-token:)[a-z-]+: write$|npm ci|npm install/mu);
  assert.ok(job.split("\n").some((line) => line.trim() === `MCP_SERVER_NAME: ${card.name}`));

  // Only server.json comes from the repository, without a persisted token.
  assert.match(job, /persist-credentials: false/u);
  assert.match(job, /sparse-checkout: server\.json\n\s+sparse-checkout-cone-mode: false/u);

  // The publisher is an exact release, pinned by its sha256 before extraction.
  assert.match(job, /^ {6}MCP_PUBLISHER_VERSION: v\d+\.\d+\.\d+$/mu);
  assert.match(job, /^ {6}MCP_PUBLISHER_SHA256: [0-9a-f]{64}$/mu);
  assert.ok(install, "the job must install the pinned publisher");
  assert.doesNotMatch(install, /releases\/latest/u);
  assert.match(install, /releases\/download\/\$\{MCP_PUBLISHER_VERSION\}\//u);
  assert.match(
    install,
    /"\$MCP_PUBLISHER_SHA256" "\$archive" \| sha256sum --check --strict\n[\s\S]*tar -xzf "\$archive"/u,
    "the checksum check must run before the archive is extracted",
  );

  // A rerun is safe: a listed version is success, other answers fail.
  assert.ok(publish, "the job must publish server.json");
  const firstLookup = publish.indexOf("lookup || state=$?");
  assert.ok(firstLookup !== -1 && firstLookup < publish.indexOf("login github-oidc"));
  assert.match(publish, /already in the MCP Registry, skipping/u);
  assert.match(publish, /"\$MCP_PUBLISHER" login github-oidc\n/u);
  assert.match(publish, /"\$MCP_PUBLISHER" publish \|\| publish_status=\$\?/u);
  assert.ok(publish.lastIndexOf("lookup || state=$?") > publish.indexOf("publish_status=$?"));
  assert.match(publish, /404\) return 1/u);
  assert.match(publish, /HTTP \$\{status\}/u);
  assert.match(publish, /Rerun the failed job/u);

  const releaseReady = indentedBlock(workflow, "release-ready", 2);
  assert.match(releaseReady, /needs: \[[^\]]*\bmcp-registry-publish\b[^\]]*\]/u);
  assert.match(security, /\| `mcp-registry-publish` \|/u);
  assert.match(security, /MCP Registry/u);
  assert.match(procedure, /Publish to the MCP Registry/u);
});

test("release procedure dispatches the identity checks only when an input changed", () => {
  const workflow = readWorkflow(".github/workflows/release.yml");
  const procedure = readFileSync("docs/development/release-procedure.md", "utf8");
  const flat = procedure.replace(/\s+/gu, " ");

  // A waiting auth_check run holds this group, so the publication dispatch queues behind it.
  assert.match(workflow, /^concurrency:\n {2}group: release\n {2}cancel-in-progress: false$/mu);
  assert.match(flat, /Dispatch the identity checks only when/u);
  for (const trigger of [
    /a publisher binding/u,
    /a trusted-publisher configuration/u,
    /an environment secret or variable/u,
    /a release credential/u,
    /authentication failure/u,
  ]) {
    assert.match(flat, trigger);
  }
  assert.match(flat, /auth_check=true/u);
  assert.match(flat, /verify-marketplace-identity\.yml/u);
  assert.match(flat, /holds the `release` concurrency group/u);
  assert.match(flat, /approve or cancel it before the publication dispatch/u);
});

// The `release` and `windows-signing` environments have no required
// reviewers. One review of the `release-approval` environment approves a run,
// so every job in a credential environment must need that approval job, and
// must not run when the approval job failed or was skipped.
test("every credential environment job needs the release-approval job", () => {
  const procedure = readFileSync("docs/development/release-procedure.md", "utf8");
  const security = readFileSync("docs/development/release-security.md", "utf8");
  const workflows = listWorkflowFiles().map((file) => ({
    file,
    doc: readParsedWorkflow(join(".github/workflows", file)),
  }));
  const { violations, credentialJobCount } = checkCredentialEnvironmentApproval(workflows);
  assert.deepEqual(violations, []);
  assert.ok(credentialJobCount >= 10, "the scan must find the credential jobs");
  assert.match(procedure, /environments\/release-approval\/deployment-branch-policies/u);
  assert.match(procedure, /release-approval environment has no required reviewer/u);
  assert.match(security, /`release-approval` environment/u);
});

const RELEASE_CI_JOB = "release-ci";

/**
 * Credential jobs of release.yml that do not need the release-ci job, with the
 * condition that keeps each one out of a tag release. `publisher-auth-check`
 * runs only when `inputs.auth_check` is true. Every other job, release-ci
 * included, then skips, so the run signs and publishes nothing.
 */
const RELEASE_CI_EXEMPT_JOBS = new Map([
  ["publisher-auth-check", "inputs.auth_check && github.ref == 'refs/heads/main'"],
]);

/** GitHub adds an implicit success() only to a condition without these functions. */
const STATUS_FUNCTION = /\b(?:always|cancelled|failure|success)\s*\(/u;

const jobCondition = (job) =>
  String(job.if ?? "")
    .trim()
    .replace(/^\$\{\{([\s\S]*)\}\}$/u, "$1")
    .trim();

/** The needs of a job that must have succeeded before the job can start. */
const needsThatMustSucceed = (job) => {
  const condition = jobCondition(job);
  if (!STATUS_FUNCTION.test(condition)) return jobNeeds(job);
  // An alternative can make a result check optional, so none of them counts.
  if (condition.includes("||")) return [];
  const terms = new Set(condition.split("&&").map((term) => term.trim()));
  return jobNeeds(job).filter((need) => terms.has(`needs.${need}.result == 'success'`));
};

/** Names the credential jobs that can start before the release-ci job passes. */
const jobsThatBypassReleaseCi = (doc) => {
  const jobs = parsedWorkflowJobs(doc);
  const waitsForCi = (name, path = new Set()) => {
    if (name === RELEASE_CI_JOB) return true;
    if (path.has(name) || jobs[name] === undefined) return false;
    const next = new Set(path).add(name);
    return needsThatMustSucceed(jobs[name]).some((need) => waitsForCi(need, next));
  };
  return Object.entries(jobs)
    .filter(([name, job]) => {
      const environment = jobEnvironment(job);
      if (environment === undefined || environment === "release-approval") return false;
      if (RELEASE_CI_EXEMPT_JOBS.get(name) === jobCondition(job)) return false;
      return !waitsForCi(name);
    })
    .map(([name]) => name);
};

test("no release credential job can start before the release-ci job passes", () => {
  const doc = readParsedWorkflow(".github/workflows/release.yml");
  const jobs = parsedWorkflowJobs(doc);

  assert.deepEqual(jobsThatBypassReleaseCi(doc), []);
  for (const name of ["release-verified", "sign", "authenticode", "type-aware-bundle-sign"]) {
    assert.ok(jobNeeds(jobs[name]).includes(RELEASE_CI_JOB), `${name} must need release-ci`);
  }
  for (const name of RELEASE_CI_EXEMPT_JOBS.keys()) {
    assert.ok(jobs[name], `${name} is exempt but does not exist`);
  }

  const gate = jobs[RELEASE_CI_JOB];
  assert.deepEqual(jobNeeds(gate), ["release-context"]);
  assert.deepEqual(gate.permissions, { contents: "read", actions: "read" });
  assert.equal(jobEnvironment(gate), undefined);
  assert.match(
    readFileSync("docs/development/release-security.md", "utf8"),
    /^\| `release-ci` \|/mu,
  );
});

test("the release build and validation jobs do not wait for the release-ci job", () => {
  const jobs = parsedWorkflowJobs(readParsedWorkflow(".github/workflows/release.yml"));
  const allNeeds = (name) => jobNeeds(jobs[name]).flatMap((need) => [need, ...allNeeds(need)]);

  for (const name of [
    "build",
    "build-napi",
    "musl-smoke",
    "pgo-plan",
    "pgo-profile",
    "pgo-profile-cross",
    "sbom",
    "type-aware-bundle",
    "validate",
  ]) {
    assert.ok(allNeeds(name).includes("release-context"), `${name} must need release-context`);
    assert.ok(!allNeeds(name).includes(RELEASE_CI_JOB), `${name} must not wait for release-ci`);
  }
});

test("the release-ci policy rejects each way around the job", () => {
  const bypassAfter = (mutate) => jobsThatBypassReleaseCi(mutateWorkflow("release.yml", mutate));
  const withoutCi = (job) => {
    job.needs = jobNeeds(job).filter((need) => need !== RELEASE_CI_JOB);
  };
  const resultCheck = "!cancelled() && needs.release-ci.result == 'success'";

  assert.deepEqual(
    bypassAfter((doc) => withoutCi(doc.jobs["type-aware-bundle-sign"])),
    ["type-aware-bundle-sign"],
  );
  assert.deepEqual(
    bypassAfter((doc) => {
      doc.jobs.sign.if = "${{ always() && !inputs.auth_check }}";
    }),
    ["sign"],
  );
  assert.deepEqual(
    bypassAfter((doc) => {
      doc.jobs.sign.if = `\${{ ${resultCheck} }}`;
    }),
    [],
  );
  assert.deepEqual(
    bypassAfter((doc) => {
      doc.jobs.sign.if = `\${{ ${resultCheck} || inputs.pgo }}`;
    }),
    ["sign"],
  );
  // A job between the gate and a publisher can hide a failed gate too.
  assert.deepEqual(
    bypassAfter((doc) => {
      doc.jobs["npm-root-approved"].if = "${{ !cancelled() }}";
    }),
    ["mcp-registry-publish"],
  );
  assert.deepEqual(
    bypassAfter((doc) => {
      doc.jobs["publisher-auth-check"].if = "github.ref == 'refs/heads/main'";
    }),
    ["publisher-auth-check"],
  );
  assert.deepEqual(
    bypassAfter((doc) => {
      doc.jobs["new-publisher"] = { environment: "${{ inputs.target }}", needs: "build" };
    }),
    ["new-publisher"],
  );
});

test("the workflow job readers accept each YAML form and refuse an unchecked one", () => {
  const job = (body) => parsedWorkflowJobs(parseWorkflow(`jobs:\n  a:\n${body}`)).a;
  assert.equal(jobEnvironment(job("    environment: release\n")), "release");
  assert.equal(jobEnvironment(job("    environment:\n      name: release\n")), "release");
  assert.equal(jobEnvironment(job("    environment: 'release'\n")), "release");
  assert.equal(jobEnvironment(job("    environment: { name: release }\n")), "release");
  assert.equal(jobEnvironment(job("    environment: ${{ inputs.env }}\n")), null);
  assert.equal(jobEnvironment(job("    environment: { name: '${{ inputs.env }}' }\n")), null);
  assert.equal(jobEnvironment(job("    runs-on: x\n")), undefined);
  assert.deepEqual(jobNeeds(job("    needs: b\n")), ["b"]);
  assert.deepEqual(jobNeeds(job("    needs: [b, release-approval]\n")), ["b", "release-approval"]);
  assert.deepEqual(jobNeeds(job("    needs:\n      - b\n      - release-approval\n    if: x\n")), [
    "b",
    "release-approval",
  ]);
});

test("release credential jobs run in the main-only release environment", () => {
  const workflow = readWorkflow(".github/workflows/release.yml");
  const procedure = readFileSync("docs/development/release-procedure.md", "utf8");
  const security = readFileSync("docs/development/release-security.md", "utf8");
  const credentialJobs = [
    "mcp-registry-publish",
    "npm-publish",
    "publish-crates",
    "publisher-auth-check",
    "sign",
    "type-aware-bundle-sign",
    "vscode-publish-marketplace",
    "vscode-publish-open-vsx",
  ];
  const jobNames = Array.from(
    indentedBlock(workflow, "jobs", 0).matchAll(/^ {2}([a-z][a-z0-9-]*):$/gmu),
    (match) => match[1],
  );
  const environmentJobs = [];

  for (const name of jobNames) {
    const job = indentedBlock(workflow, name, 2);
    const inEnvironment = /^ {4}environment: release$/mu.test(job);
    const inSigningEnvironment =
      name === "authenticode" && /^ {4}environment: windows-signing$/mu.test(job);
    const holdsCredentials =
      /\$\{\{\s*secrets\.(?!GITHUB_TOKEN\b)/u.test(job) || /^\s+id-token: write$/mu.test(job);

    if (inEnvironment) {
      environmentJobs.push(name);
    }
    assert.ok(
      !holdsCredentials || inEnvironment || inSigningEnvironment,
      `${name} holds publication credentials outside the release environment`,
    );
    if (!inSigningEnvironment && name !== "release-approval") {
      assert.doesNotMatch(job, /^ {4}environment:(?! release$)/mu);
    }
  }

  assert.deepEqual(environmentJobs.toSorted(), credentialJobs);
  assert.match(procedure, /environments\/release\/deployment-branch-policies/u);
  assert.match(procedure, /environments\/windows-signing\/deployment-branch-policies/u);
  assert.match(procedure, /exists at both levels; delete the repository copy/u);
  assert.match(procedure, /unprotected by the release environment/u);
  assert.match(security, /Its deployment branch policy admits `main` only/u);
});

test("release keeps the version tag last and requires curated public notes", () => {
  const workflow = readWorkflow(".github/workflows/release.yml");
  const context = indentedBlock(workflow, "release-context", 2);
  const releaseAssets = indentedBlock(workflow, "release-assets", 2);
  const procedure = readFileSync("docs/development/release-procedure.md", "utf8");
  const downloadStep = releaseAssets.indexOf("- name: Download all artifacts");
  const absentTagStep = releaseAssets.indexOf("- name: Reconfirm release tag is absent");
  const assembleStep = releaseAssets.indexOf("- name: Assemble release asset bundle");
  const uploadStep = releaseAssets.indexOf("- name: Upload release asset bundle");
  const workflowDispatch = procedure.indexOf("gh workflow run release.yml");
  const downloadBundle = procedure.indexOf("--name release-assets");
  const stageDigestCheck = procedure.indexOf("node scripts/approve-npm-stage.mjs");
  const stageApprove = procedure.indexOf("It runs `npm stage approve`");
  const signedTag = procedure.indexOf('git tag -s "$TAG"');
  const createRelease = procedure.indexOf('gh release create "$TAG"');

  assert.notEqual(downloadStep, -1, "release must download every built artifact");
  assert.notEqual(absentTagStep, -1, "release must reconfirm tag absence");
  assert.notEqual(assembleStep, -1, "release must assemble the final asset bundle");
  assert.notEqual(uploadStep, -1, "release must store the final asset bundle");
  assert.ok(downloadStep < absentTagStep);
  assert.ok(absentTagStep < assembleStep);
  assert.ok(assembleStep < uploadStep);
  assert.match(workflow, /^  workflow_dispatch:$/mu);
  assert.match(workflow, /^\s{6}tag:$/mu);
  assert.doesNotMatch(workflow, /^\s{6}release_id:$/mu);
  assert.doesNotMatch(workflow, /^  push:\n\s+tags:/mu);
  assert.doesNotMatch(workflow, /github\.ref_name|refs\/tags\/v/mu);
  assert.match(context, /GITHUB_REF.*refs\/heads\/main/su);
  assert.match(context, /node scripts\/release-channel\.mjs outputs --tag "\$TAG_NAME"/u);
  // The immutability gate lives in the maintainer flow: the endpoint is not
  // readable with any grantable GITHUB_TOKEN scope.
  assert.doesNotMatch(context, /\$\{GITHUB_REPOSITORY\}\/immutable-releases/u);
  assert.match(procedure, /immutable-releases/u);
  assert.match(procedure, /Release immutability is not enabled/u);
  assert.match(context, /Release tag .* already exists; tag creation must remain near the end/u);
  assert.match(releaseAssets, /Release tag .* appeared before publication completed/u);
  assert.match(releaseAssets, /No release assets were downloaded/u);
  assert.match(releaseAssets, /Duplicate release asset name/u);
  assert.match(releaseAssets, /name: release-assets/u);
  assert.match(releaseAssets, /if-no-files-found: error/u);
  assert.match(releaseAssets, /retention-days: 7/u);
  assert.doesNotMatch(
    workflow,
    /gh release create|softprops\/action-gh-release|git tag|git push origin/u,
  );

  assert.match(
    procedure,
    /Draft curated public GitHub release notes before starting the publication/u,
  );
  assert.match(procedure, /exact full-changelog comparison URL/u);
  assert.match(procedure, /non-empty body/u);
  assert.match(procedure, /release title must be/u);
  assert.match(procedure, /release title or notes contain an em-dash/u);
  assert.match(procedure, /name no competing or upstream third-party project/u);
  // The curated notes are drafted from the changelog section, which is the one
  // half of the metadata the tag-last workflow can still read at dispatch.
  assert.match(context, /node scripts\/verify-release-metadata\.mjs --tag "\$TAG_NAME"/u);
  assert.match(procedure, /scripts\/verify-release-metadata\.mjs/u);
  assert.match(procedure, /--name release-assets/u);
  assert.match(procedure, /--verify-tag/u);
  assert.match(procedure, /--notes-file "\$NOTES_FILE"/u);
  assert.notEqual(workflowDispatch, -1, "procedure must dispatch the release workflow");
  assert.notEqual(downloadBundle, -1, "procedure must download the exact run asset bundle");
  assert.notEqual(signedTag, -1, "procedure must create a signed release tag");
  assert.notEqual(createRelease, -1, "procedure must create the immutable release");
  assert.ok(workflowDispatch < downloadBundle, "workflow must complete before asset download");
  assert.ok(downloadBundle < signedTag, "asset bundle must exist before tag creation");
  assert.notEqual(
    stageDigestCheck,
    -1,
    "procedure must compare the staged root with the run artifact",
  );
  assert.notEqual(stageApprove, -1, "procedure must approve the staged fallow root");
  assert.ok(workflowDispatch < stageDigestCheck, "workflow must complete before the stage check");
  assert.ok(stageDigestCheck < stageApprove, "staged bytes must be verified before approval");
  assert.ok(stageApprove < signedTag, "the staged root must be approved before tag creation");
  assert.ok(signedTag < createRelease, "signed tag must exist before release creation");
});

test("publication re-checks the release metadata the tag-last workflow cannot read", () => {
  const workflow = readWorkflow(".github/workflows/release-published.yml");
  const job = indentedBlock(workflow, "release-metadata", 2);
  const procedure = readFileSync("docs/development/release-procedure.md", "utf8");

  assert.match(workflow, /^on:\n {2}release:\n {4}types: \[published\]$/mu);
  assert.match(workflow, /^permissions: \{\}$/mu);
  assert.match(job, /permissions:\n\s+contents: read/u);
  assert.match(job, /persist-credentials: false/u);
  assert.match(job, /--json name,body,isDraft,isPrerelease/u);
  assert.match(job, /node scripts\/verify-release-metadata\.mjs/u);
  assert.match(job, /--release-json release\.json/u);

  // The tag name comes from the event, so it reaches the shell as an
  // environment variable and never as a template expansion inside `run:`.
  assert.match(job, /TAG_NAME: \$\{\{ github\.event\.release\.tag_name \}\}/u);
  const runBlocks = job
    .split(/^\s+run: \|?$/mu)
    .slice(1)
    .join("\n");
  assert.doesNotMatch(runBlocks, /\$\{\{ github\.event/u);

  // Checking out an event-controlled ref is what makes a release-triggered
  // workflow exploitable; the default branch already carries the changelog.
  assert.doesNotMatch(job, /^\s+ref:/mu);

  assert.match(procedure, /release-published\.yml/u);
});

test("publication runs the Action on Linux with binary verification on", () => {
  const workflow = readWorkflow(".github/workflows/release-published.yml");
  const job = indentedBlock(workflow, "action-smoke", 2);

  assert.match(job, /runs-on: ubuntu-/u);
  assert.match(job, /permissions:\n\s+contents: read/u);
  assert.match(job, /persist-credentials: false/u);
  assert.match(job, /uses: \.\//u);
  // The job exists to run the verifier. A skip, or a pinned CLI version,
  // makes it pass on a release that is broken for users.
  assert.doesNotMatch(job, /FALLOW_SKIP_BINARY_VERIFY/u);
  assert.doesNotMatch(workflow, /FALLOW_INSTALL_DRY_RUN|use-candidate|fallow-cli/u);
  // A stable release leaves `version` empty, so the Action resolves its default
  // range as a user does. The default never selects a release candidate, so only
  // a release candidate sets its exact version.
  assert.deepEqual(job.match(/^\s+version:.*$/gmu), [
    "          version: ${{ steps.release.outputs.channel == 'rc' && steps.release.outputs.version || '' }}",
  ]);
  assert.match(job, /node scripts\/release-channel\.mjs outputs --tag "\$TAG_NAME"/u);
  assert.match(
    job,
    /if \[ "\$RELEASE_CHANNEL" = stable \]; then\n\s+echo "fallow_version=/u,
    "only a stable release moves the plugin release in fallow-skills",
  );
  const runBlocks = job
    .split(/^\s+run: \|?$/mu)
    .slice(1)
    .join("\n");
  assert.doesNotMatch(runBlocks, /\$\{\{ github\.event/u);
  assert.doesNotMatch(job, /^\s+ref:/mu);

  const syncJob = indentedBlock(workflow, "sync-skills-release", 2);
  assert.match(syncJob, /needs: \[action-smoke\]/u);
  assert.match(syncJob, /permissions:\n\s+contents: read/u);
  assert.match(syncJob, /!github\.event\.release\.draft/u);
  assert.match(syncJob, /!github\.event\.release\.prerelease/u);
  assert.match(syncJob, /uses: \.\/\.github\/workflows\/skills-companion-sync\.yml/u);
  assert.match(
    syncJob,
    /fallow_version: \$\{\{ needs\.action-smoke\.outputs\.fallow_version \}\}/u,
  );
  assert.doesNotMatch(syncJob, /secrets:\s+inherit/u);
});

test("release verifies committed signing-key parity before signing", () => {
  const workflow = readWorkflow(".github/workflows/release.yml");
  const parityStep = workflow.indexOf("- name: Verify binary-signing public key parity");
  const signingStep = workflow.indexOf("- name: Sign raw binaries");

  assert.notEqual(parityStep, -1, "release must verify signing-key parity");
  assert.notEqual(signingStep, -1, "release must sign raw binaries");
  assert.ok(parityStep < signingStep, "release must verify public-key parity before signing");

  const parityBlock = workflow.slice(parityStep, signingStep);
  assert.match(
    parityBlock,
    /ED25519_BINARY_SIGNING_PUBLIC_KEY: \$\{\{ vars\.ED25519_BINARY_SIGNING_PUBLIC_KEY \}\}/u,
  );
  assert.match(parityBlock, /node scripts\/signing-key-parity\.mjs --release-env/u);
  assert.doesNotMatch(parityBlock, /ED25519_BINARY_SIGNING_PRIVATE_KEY|secrets\./u);
});

test("release makes and checks an ML-DSA-65 signature next to every Ed25519 signature", () => {
  const workflow = readWorkflow(".github/workflows/release.yml");
  const step = (name) => {
    const start = workflow.indexOf(`- name: ${name}\n`);
    assert.notEqual(start, -1, `missing release step: ${name}`);
    const end = workflow.indexOf("\n      - ", start + 1);
    return workflow.slice(start, end === -1 ? undefined : end);
  };

  for (const name of ["Sign raw binaries", "Sign type-aware bundles"]) {
    const block = step(name);
    assert.match(
      block,
      /MLDSA65_BINARY_SIGNING_PRIVATE_KEY: \$\{\{ secrets\.MLDSA65_BINARY_SIGNING_PRIVATE_KEY \}\}/u,
      name,
    );
    assert.match(
      block,
      /MLDSA65_BINARY_SIGNING_PUBLIC_KEY: \$\{\{ vars\.MLDSA65_BINARY_SIGNING_PUBLIC_KEY \}\}/u,
      name,
    );
    assert.match(block, /node \.github\/scripts\/sign-binary-mldsa\.mjs /u, name);
    assert.match(block, /node \.github\/scripts\/verify-binary-mldsa\.mjs /u, name);
  }

  const parityBlocks = workflow.split("- name: Verify binary-signing public key parity").slice(1);
  assert.equal(parityBlocks.length, 2);
  for (const block of parityBlocks) {
    const parity = block.slice(0, block.indexOf("\n      - "));
    assert.match(
      parity,
      /MLDSA65_BINARY_SIGNING_PUBLIC_KEY: \$\{\{ vars\.MLDSA65_BINARY_SIGNING_PUBLIC_KEY \}\}/u,
    );
    assert.doesNotMatch(parity, /secrets\./u);
  }

  // Every uploaded or staged Ed25519 signature has an ML-DSA-65 sibling.
  const ed25519Paths = [
    ...workflow.matchAll(
      /^\s+((?:unsigned-binaries|npm-payload|unsigned-type-aware)\/.+)\.sig$/gmu,
    ),
  ]
    .map((match) => match[1])
    .filter((path) => !path.endsWith(".mldsa65"));
  assert.ok(ed25519Paths.length >= 7, ed25519Paths.join("\n"));
  for (const path of ed25519Paths) {
    assert.ok(
      workflow.includes(`${path}.mldsa65.sig`),
      `missing ML-DSA-65 sibling for ${path}.sig`,
    );
  }
  const staging = step("Stage npm platform payload (multicall binary as fallow)");
  assert.match(staging, /"npm-payload\/fallow\$\{ext\}\.mldsa65\.sig"/u);
  assert.match(staging, /"npm-payload\/fallow-similar-code\$\{ext\}\.mldsa65\.sig"/u);

  const provider = step("Verify signed provider and release size ceiling");
  assert.match(
    provider,
    /verify-binary-mldsa\.mjs "\$SIDECAR_BIN" "\$\{SIDECAR_BIN\}\.mldsa65\.sig"/u,
  );
  assert.match(provider, /signing-key-parity\.mjs --print-mldsa65-spki/u);
});

test("VS Code CI runs the extension-host integration suite with a pinned cached download", () => {
  const workflow = readWorkflow(".github/workflows/ci.yml");
  const vscodeJob = indentedBlock(workflow, "vscode", 2);
  const changesJob = indentedBlock(workflow, "changes", 2);
  const vscodeFilter = indentedBlock(changesJob, "vscode", 12);

  assert.match(workflow, /^  pull_request:$/m, "CI must run for pull requests");
  assert.match(vscodeJob, /needs\.changes\.outputs\.vscode == 'true'/);
  assert.match(vscodeJob, /persist-credentials: false/);
  assert.match(vscodeJob, /version: 11\.25\.0/);
  assert.match(vscodeJob, /pnpm audit --prod/);
  assert.match(vscodeFilter, /editors\/vscode\/\*\*/);
  assert.match(vscodeFilter, /\.github\/workflows\/ci\.yml/);
  for (const path of ["crates/**", "Cargo.toml", "Cargo.lock", "rust-toolchain.toml"]) {
    assert.ok(listedPaths(vscodeFilter).includes(path), `VS Code filter is missing ${path}`);
  }
  assert.match(vscodeJob, /uses: \.\/\.github\/actions\/setup-rust/);
  assert.match(
    vscodeJob,
    /name: Build current multicall binary\n\s+run: cargo build -p fallow-multicall --bin fallow-multicall/,
  );
  assert.match(
    vscodeJob,
    /name: Cache VS Code test download[\s\S]*uses: actions\/cache@[0-9a-f]{40}[\s\S]*path: \/tmp\/fallow-vscode-test-cache[\s\S]*key: .*vscode-1\.96\.0/,
  );
  assert.match(
    vscodeJob,
    /name: Run VS Code extension-host integration tests\n\s+run: cd editors\/vscode && xvfb-run -a pnpm test:integration/,
  );
  assert.match(
    vscodeJob,
    /name: Run VS Code real CLI and LSP contract smoke[\s\S]*FALLOW_BIN: \$\{\{ github\.workspace \}\}\/target\/debug\/fallow-multicall[\s\S]*run: xvfb-run -a pnpm --dir editors\/vscode run test:integration:real/,
  );

  const harness = readFileSync("editors/vscode/test/integration/runTest.ts", "utf8");
  const packageJson = readFileSync("editors/vscode/package.json", "utf8");
  assert.match(packageJson, /"packageManager": "pnpm@11\.25\.0"/);
  assert.match(harness, /version: "1\.96\.0"/);
});

test("coverage runs with read-only permissions on every push to main", () => {
  const workflow = readWorkflow(".github/workflows/coverage.yml");
  const coverageJob = indentedBlock(workflow, "coverage", 2);
  const pushTrigger = indentedBlock(workflow, "push", 2);

  // Coverage moved off pull requests to keep the job count low on the free
  // runner plan. The release gate needs a coverage run on each release
  // commit, so the push trigger must not have a path filter.
  assert.doesNotMatch(workflow, /^  pull_request:/m, "coverage runs on main, not on pull requests");
  assert.match(workflow, /^  workflow_dispatch:$/m);
  assert.match(pushTrigger, /branches: \[main\]/);
  assert.doesNotMatch(pushTrigger, /paths:/, "every push to main must get a coverage run");
  assert.match(workflow, /startsWith\(github\.event\.head_commit\.message, 'chore: release v'\)/);
  assert.match(coverageJob, /^    name: Coverage$/m);
  assert.match(coverageJob, /permissions:\n\s+contents: read/);
  assert.match(coverageJob, /persist-credentials: false/);
  assert.match(coverageJob, /name: Enforce coverage floor/);
  assert.doesNotMatch(coverageJob, /coverage_policy/);
  assert.match(coverageJob, /badge_color: \$\{\{ steps\.badge\.outputs\.color \}\}/);
  assert.doesNotMatch(coverageJob, /name: Store coverage metrics/);
  assert.doesNotMatch(coverageJob, /name: Update coverage badge/);
});

test("coverage workflows pool raw profiles without per-PID files", () => {
  for (const [file, jobName] of [
    ["coverage.yml", "coverage"],
    ["branch-coverage.yml", "branch-coverage"],
  ]) {
    const job = indentedBlock(readWorkflow(`.github/workflows/${file}`), jobName, 2);
    const covSteps = workflowSteps(job).filter((step) =>
      /\bcargo\s+(?:\+\S+\s+)?llvm-cov\b/u.test(step),
    );
    assert.equal(covSteps.length, 1, `${file} must have one cargo llvm-cov step`);
    const envBlock = indentedBlock(covSteps[0], "env", 8);
    const match = envBlock.match(/^ {10}LLVM_PROFILE_FILE_NAME:\s*(\S+)$/mu);
    assert.ok(match, `${file} cargo llvm-cov step must set LLVM_PROFILE_FILE_NAME`);
    const template = match[1].replace(/^['"]|['"]$/gu, "");
    assert.doesNotMatch(
      template,
      /[/\\]/u,
      `${file} LLVM_PROFILE_FILE_NAME must be a basename so cargo-llvm-cov merges target_dir/*.profraw`,
    );
    assert.match(
      template,
      /\.profraw$/u,
      `${file} LLVM_PROFILE_FILE_NAME must end with .profraw for cargo-llvm-cov`,
    );
    const mergeTokens = template.match(/%[1-9]?m/gu) ?? [];
    assert.equal(
      mergeTokens.length,
      1,
      `${file} LLVM_PROFILE_FILE_NAME must contain exactly one LLVM %Nm merge-pool token`,
    );
    assert.doesNotMatch(
      template,
      /%p/u,
      `${file} LLVM_PROFILE_FILE_NAME must omit %p so spawned processes do not exhaust disk space`,
    );
  }
});

test("coverage publication is isolated to trusted events and write permissions", async () => {
  const { runInNewContext } = await import("node:vm");
  const workflow = readWorkflow(".github/workflows/coverage.yml");
  const publishJob = indentedBlock(workflow, "publish", 2);

  assert.match(publishJob, /permissions:\n\s+contents: write/);
  assert.match(publishJob, /needs: coverage/);
  const condition = publishJob.match(/^    if: >-\n((?: {6}.+\n)+)/mu)[1];
  for (const [event_name, ref, result, expected] of [
    ["push", "refs/heads/main", "success", true],
    ["workflow_dispatch", "refs/heads/main", "success", true],
    ["workflow_dispatch", "refs/heads/v4", "success", false],
    ["push", "refs/heads/v4", "success", false],
    ["push", "refs/heads/main", "failure", false],
    ["schedule", "refs/heads/main", "success", false],
  ]) {
    const context = { github: { event_name, ref }, needs: { coverage: { result } } };
    assert.equal(runInNewContext(condition, context), expected, `${event_name} ${ref} ${result}`);
  }
  assert.match(publishJob, /BADGE_COLOR: \$\{\{ needs\.coverage\.outputs\.badge_color \}\}/);
  assert.doesNotMatch(publishJob, /store-benchmark|gh-pages/);
  assert.match(publishJob, /name: Update coverage badge/);
  assert.doesNotMatch(publishJob, /\b(?:cargo|npm|pnpm)\b/);
});

test("coverage producer conformance rides the check job instead of a job of its own", () => {
  const workflow = readWorkflow(".github/workflows/ci.yml");
  const checkJob = indentedBlock(workflow, "check", 2);
  const rustPaths = listedPaths(indentedBlock(workflow, "rust", 12));

  assert.match(
    checkJob,
    /name: Run coverage producer conformance\n\s+if: matrix\.partition == 1\n(?:\s+#.*\n)*\s+run: npm run check:coverage-producers/,
    "deleting the census step must fail this test rather than pass silently",
  );
  assert.ok(
    checkJob.indexOf("name: Run tests") < checkJob.indexOf("name: Run coverage producer"),
    "the census needs the binary cargo test --bins already produced",
  );
  assert.ok(
    matchesListedPath(rustPaths, "tests/coverage-producer-corpus/manifest.json"),
    "the corpus must already be inside the filter that gates the check job",
  );
  assert.ok(matchesListedPath(rustPaths, "crates/engine/src/health/scoring.rs"));
});

test("the pinned coverage producers are covered by dependabot", () => {
  const config = readWorkflow(".github/dependabot.yml");

  assert.match(
    config,
    /package-ecosystem: npm\n\s+directory: \/tests\/coverage-producer-corpus\/producers/,
    "no npm directory is covered automatically, so the pin would never move",
  );
});

test("push runs of the release commit are never cancelled", async () => {
  const { REQUIRED_WORKFLOWS } = await import("./verify-release-ci.mjs");

  // The release gate needs a finished run of each required workflow on the
  // release commit. A workflow that cancels older push runs must give the
  // release commit a concurrency group of its own.
  for (const { file } of REQUIRED_WORKFLOWS) {
    const workflow = readWorkflow(`.github/workflows/${file}`);
    const cancel = workflow.match(/^ {2}cancel-in-progress: (.+)$/m)?.[1];
    if (cancel === undefined || cancel === "false") continue;
    const concurrency = indentedBlock(workflow, "concurrency", 0);
    if (cancel === "${{ github.event_name == 'pull_request' }}") {
      // Push runs never cancel a started run. A newer run of a shared group
      // still drops the queued run, so the release commit needs a group of
      // its own.
      assert.match(concurrency, /github\.(sha|run_id)/, `${file} needs a group per push run`);
      if (/github\.event_name == 'push'/.test(concurrency)) {
        assert.match(
          concurrency.match(/^ {2}group: (.+)$/m)?.[1] ?? "",
          /!startsWith\(github\.event\.head_commit\.message, 'chore: release v'\)/,
          `${file} group must exempt the release commit`,
        );
      }
      continue;
    }
    for (const key of ["group", "cancel-in-progress"]) {
      assert.match(
        concurrency.match(new RegExp(`^ {2}${key}: (.+)$`, "m"))?.[1] ?? "",
        /!startsWith\(github\.event\.head_commit\.message, 'chore: release v'\)/,
        `${file} ${key} must exempt the release commit`,
      );
    }
  }
});

test("a started CI run on main always finishes, and a queued one gives way", async () => {
  const { runInNewContext } = await import("node:vm");
  const concurrency = indentedBlock(readWorkflow(".github/workflows/ci.yml"), "concurrency", 0);
  const group = concurrency.match(/^  group: "(.+)"$/m)[1];
  const cancel = concurrency.match(/^  cancel-in-progress: \$\{\{ (.+) \}\}$/m)[1];
  const evaluate = (event_name, run_id, message = "fix: a change") => {
    const github = {
      event_name,
      ref: event_name === "pull_request" ? "refs/pull/1/merge" : "refs/heads/main",
      run_id,
      event: { head_commit: { message } },
    };
    return {
      group: group.replace(/\$\{\{ (.+?) \}\}/g, (_, expression) =>
        runInNewContext(expression, { github, startsWith: (a, b) => a.startsWith(b) }),
      ),
      cancel: runInNewContext(cancel, { github }),
    };
  };
  assert.equal(evaluate("pull_request", 100).cancel, true);
  assert.equal(evaluate("pull_request", 100).group, evaluate("pull_request", 101).group);
  // The README badge shows the last CI run on main, and a cancelled run
  // shows as failing, so a push run never cancels a started run.
  assert.equal(evaluate("push", 100).cancel, false);
  assert.equal(evaluate("push", 100).group, evaluate("push", 101).group);
  assert.notEqual(evaluate("push", 100).group, evaluate("pull_request", 100).group);
  const release = (id) => evaluate("push", id, "chore: release v1.2.3").group;
  assert.notEqual(release(100), release(101));
  assert.notEqual(release(100), evaluate("push", 100).group);
  for (const event of ["workflow_dispatch", "schedule"]) {
    assert.equal(evaluate(event, 100).cancel, false);
    assert.notEqual(evaluate(event, 100).group, evaluate(event, 101).group);
  }
});

test("main change detection reads the previous run through the Actions API", () => {
  for (const file of ["ci.yml", "coverage.yml"]) {
    const job = indentedBlock(readWorkflow(`.github/workflows/${file}`), "changes", 2);
    // A replaced queued run leaves the previous commit without a result, so
    // the prose-only skip must check that run.
    assert.match(job, /^ {6}actions: read$/mu, file);
    assert.match(
      job,
      /env:\n {10}GITHUB_TOKEN: \$\{\{ github\.token \}\}\n {8}run: node scripts\/ci-change-policy\.mjs/u,
      file,
    );
  }
});

test("the release checks the release commit subject that concurrency exempts", () => {
  const workflow = readWorkflow(".github/workflows/release.yml");
  const context = indentedBlock(workflow, "release-context", 2);

  assert.match(context, /git log -1 --format=%s/);
  assert.match(context, /"chore: release \$\{TAG_NAME\}"/);
  // The subject check must run before the CI gate waits.
  assert.match(indentedBlock(workflow, "release-ci", 2), /^ {4}needs: release-context$/mu);
});

test("CI runs the mutation runner tests at the declared runtime floors", () => {
  const workflow = readWorkflow(".github/workflows/ci.yml");
  const job = indentedBlock(workflow, "mutation-runner-floor", 2);
  const protocol = JSON.parse(
    readFileSync("crates/mutation-runner/mutation-runner-protocol.json", "utf8"),
  );
  const runners = new Set(protocol.runners.map((runner) => runner.name));

  // The job reads each floor from the protocol, so a floor change needs no
  // workflow change.
  for (const runner of ["node-test", "bun-test"]) {
    assert.ok(runners.has(runner), `the protocol must declare ${runner}`);
    assert.match(job, new RegExp(`floor ${runner}\\)`, "u"));
  }
  assert.match(job, /node-version: \$\{\{ steps\.floor\.outputs\.node \}\}/u);
  assert.match(job, /bun-version: \$\{\{ steps\.floor\.outputs\.bun \}\}/u);
  assert.match(job, /test "\$\(node --version\)" = "v\$NODE_FLOOR"/u);
  assert.match(job, /test "\$\(bun --version\)" = "\$BUN_FLOOR"/u);
  // Without Bun the bun-test suite skips. The job must fail instead.
  assert.match(
    job,
    /FALLOW_REQUIRE_BUN: '1'\n\s+run: node scripts\/check-temp-leaks\.mjs -- node --test tools\/mutation-runner\/test\/\*\.test\.mjs/u,
  );
  assert.match(job, /persist-credentials: false/u);
  assert.match(indentedBlock(workflow, "ci-ok", 2), /mutation-runner-floor/u);
});

// A test that leaves a folder in the system temp directory fills a developer
// machine and a reused runner. The guard fails such a step in CI.
test("CI runs each JS test suite through the temp folder guard", () => {
  const workflow = readWorkflow(".github/workflows/ci.yml");
  const suites = [
    ["js-lint", "scripts/*.test.mjs"],
    ["js-lint", "tools/type-aware-sidecar/test/*.test.mjs"],
    ["js-lint", "tools/mutation-runner/test/*.test.mjs"],
    ["mutation-runner-floor", "tools/mutation-runner/test/*.test.mjs"],
    ["npm-package", ".github/scripts/*.test.mjs"],
  ];
  for (const [jobName, glob] of suites) {
    const job = indentedBlock(workflow, jobName, 2);
    const runs = job.split("\n").filter((line) => line.includes(`node --test ${glob}`));
    assert.notEqual(runs.length, 0, `${jobName} must run ${glob}`);
    for (const line of runs) {
      assert.match(line, /run: node scripts\/check-temp-leaks\.mjs -- node --test /u, line);
    }
  }
});

// Fallow reads the scripts of package.json to find entry points. Without this
// script, each `scripts/*.test.mjs` file reads as an unused file, because only
// the CI workflow runs them.
test("package.json runs the script tests that CI runs", () => {
  const manifest = JSON.parse(readFileSync("package.json", "utf8"));
  assert.equal(manifest.scripts["test:scripts"], "node --test scripts/*.test.mjs");
});

test("CI builds and tests the instrument package", () => {
  const workflow = readWorkflow(".github/workflows/ci.yml");
  const job = indentedBlock(workflow, "instrument", 2);
  const paths = listedPaths(indentedBlock(workflow, "instrument", 12));

  // No other job reads this Cargo workspace, so each check must be here.
  for (const command of [
    "cargo fmt --all --check",
    "cargo clippy --locked --workspace --all-targets -- -D warnings",
    "cargo test --locked -p fallow-instrument-node -p fallow_wall_time",
    "cargo deny --config ../../deny.toml check",
    "npm run build:debug -- -- --locked",
    "git add --intent-to-add index.js index.d.ts && git diff --exit-code -- index.js index.d.ts",
    "npm test",
    "npm run test:bun",
  ]) {
    assert.ok(job.includes(`run: ${command}\n`), command);
  }
  // A packing error must fail the pull request, not the release run.
  assert.match(job, /node scripts\/pack\.mjs --version "\$version"/u);
  assert.match(job, /node scripts\/test-tarballs\.mjs --tarballs "\$tarballs"/u);
  // The parity test needs the platform binary of the reference package, which
  // is an optional dependency.
  assert.doesNotMatch(job, /run: npm ci .*--omit/u);
  assert.match(job, /persist-credentials: false/u);
  assert.match(job, /needs\.changes\.outputs\.instrument == 'true'/u);
  for (const path of ["tools/instrument/**", "rust-toolchain.toml", "deny.toml"]) {
    assert.ok(paths.includes(path), `the instrument filter must list ${path}`);
  }
  assert.match(indentedBlock(workflow, "ci-ok", 2), /\bneeds: \[[^\]]*\binstrument,/u);
});

test("the instrument package has one instrumenter version", () => {
  const manifest = JSON.parse(readFileSync("tools/instrument/package.json", "utf8"));
  const cargo = readFileSync("tools/instrument/Cargo.toml", "utf8");
  const pinned = /^oxc_coverage_instrument = \{ version = "=([^"]+)"/mu.exec(cargo)?.[1];

  // The parity test is valid only when both sides have the same version.
  assert.ok(pinned);
  assert.equal(manifest.devDependencies["oxc-coverage-instrument"], pinned);
  assert.equal(/^oxc_coverage_transform = "=([^"]+)"/mu.exec(cargo)?.[1], pinned);
  assert.equal(/^version = "([^"]+)"/mu.exec(cargo)?.[1], manifest.version);
  // Only the tarballs of scripts/pack.mjs hold the addons, so npm must refuse
  // a publication from the directory itself.
  assert.equal(manifest.private, true);

  // One pull request moves the pins together, so Dependabot moves none.
  const blocks = readFileSync(".github/dependabot.yml", "utf8")
    .split(/^ {2}- package-ecosystem: /mu)
    .filter((block) => /^ {4}directory: \/tools\/instrument$/mu.test(block));
  const ignored = Object.fromEntries(
    blocks.map((block) => [
      block.split("\n", 1)[0],
      Array.from(block.matchAll(/dependency-name: ['"]?([^'"\s]+)/gu), (match) => match[1]),
    ]),
  );
  assert.ok(ignored.cargo?.includes("oxc_*"));
  assert.ok(ignored.npm?.includes("oxc-coverage-instrument"));
});

test("the instrument release publishes only an approved run", () => {
  const workflow = readWorkflow(".github/workflows/release-instrument.yml");
  const parsed = parseWorkflow(workflow, ".github/workflows/release-instrument.yml");
  const parsedJobs = parsedWorkflowJobs(parsed);
  const names = Object.keys(parsedJobs);
  const jobs = Object.fromEntries(names.map((name) => [name, indentedBlock(workflow, name, 2)]));
  const having = (pattern) => names.filter((name) => pattern.test(jobs[name]));

  // A tag or push trigger publishes without a dispatch by a maintainer.
  assert.deepEqual(workflowTriggers(parsed), ["workflow_dispatch"]);
  assert.deepEqual(parsed.permissions, {});

  // A dry run skips these jobs, so it needs no person and no credential.
  const privileged = ["release-approval", "publish", "tag"];
  assert.deepEqual(having(/^ {4}if: \$\{\{ inputs\.publish \}\}$/mu), privileged);
  assert.deepEqual(
    names.filter((name) => jobEnvironment(parsedJobs[name]) !== undefined),
    ["release-approval", "publish"],
  );
  assert.deepEqual(having(/id-token: write/u), ["publish"]);
  assert.deepEqual(having(/contents: write/u), ["tag"]);
  assert.doesNotMatch(workflow, /secrets\.|--allow-stage-publish/u);
  for (const name of names.filter((job) => !privileged.includes(job))) {
    assert.deepEqual(parsedJobs[name].permissions, { contents: "read" }, name);
    for (const need of jobNeeds(parsedJobs[name])) {
      assert.ok(!privileged.includes(need), `${name} must not wait for ${need}`);
    }
  }

  // The publish job runs after all tests and installs no dependency.
  assert.deepEqual(jobNeeds(parsedJobs.publish).toSorted(), [
    "context",
    "pack",
    "release-approval",
    "smoke",
    "validate",
  ]);
  assert.doesNotMatch(jobs.publish, /npm (?:ci|install)|npx /u);
  assert.ok(jobNeeds(parsedJobs.tag).includes("publish"));
  // `inputs.version` is free text, so no shell line may contain it.
  assert.deepEqual(
    Array.from(
      workflow.matchAll(/^.*\$\{\{ inputs\.version \}\}.*$/gmu),
      ([line]) => line.trim().split(":", 1)[0],
    ),
    ["run-name", "VERSION", "VERSION"],
  );
});

test("the instrument release builds and tests each platform package", async () => {
  const { PLATFORM_PACKAGES, ROOT_PACKAGE } =
    await import("../tools/instrument/scripts/packages.mjs");
  const workflow = readWorkflow(".github/workflows/release-instrument.yml");
  const expected = PLATFORM_PACKAGES.map((name) => name.slice(ROOT_PACKAGE.length + 1));
  const { napi } = JSON.parse(readFileSync("tools/instrument/package.json", "utf8"));
  const matrixOf = (job, field) =>
    Array.from(
      indentedBlock(workflow, job, 2).matchAll(new RegExp(`^ +(?:- )?${field}: (\\S+)$`, "gmu")),
      (match) => match[1],
    ).filter((value) => !value.startsWith("$"));

  assert.deepEqual(matrixOf("build", "platform").toSorted(), expected.toSorted());
  assert.deepEqual(matrixOf("build", "target").toSorted(), napi.targets.toSorted());
  assert.deepEqual([...new Set(matrixOf("smoke", "platform"))].toSorted(), expected.toSorted());
  const smoke = indentedBlock(workflow, "smoke", 2);
  // The floor of `engines.node`.
  assert.match(smoke, /node-version: '22'/u);
  assert.match(smoke, /- platform: linux-x64-gnu\n +os: \S+\n +bun: true\n/u);
  assert.match(smoke, /run: node \S+test-tarballs\.mjs .*matrix\.bun && '--bun'/u);
  // A musl addon loads only in a musl container.
  for (const cpu of ["arm64", "x64"]) {
    const leg = new RegExp(
      `- platform: linux-${cpu}-musl\\n +os: \\S+\\n +image: node@sha256:`,
      "u",
    );
    assert.match(smoke, leg);
  }
});

test("CI runs clippy on the similar-code sidecar workspace", () => {
  const workflow = readWorkflow(".github/workflows/ci.yml");
  const job = indentedBlock(workflow, "similar-code-sidecar", 2);
  const paths = listedPaths(indentedBlock(workflow, "similar-code-sidecar", 12));

  // The sidecar is a separate Cargo workspace, so the workspace clippy run
  // in check-lint does not lint it.
  assert.match(
    job,
    /run: cargo clippy --locked --manifest-path tools\/similar-code-sidecar\/Cargo\.toml --target-dir target --all-targets -- -D warnings/u,
  );
  assert.match(job, /uses: \.\/\.github\/actions\/setup-rust\n\s+with:\n\s+components: clippy/u);
  assert.match(job, /needs\.changes\.outputs\.similar-code-sidecar == 'true'/u);
  assert.match(job, /persist-credentials: false/u);
  // build.rs reads the protocol file, so a change there must lint too.
  for (const path of [
    "tools/similar-code-sidecar/**",
    "crates/similar/similar-code-protocol.json",
    "rust-toolchain.toml",
  ]) {
    assert.ok(paths.includes(path), `the similar-code-sidecar filter must list ${path}`);
  }
  assert.match(
    indentedBlock(workflow, "outputs", 4),
    /similar-code-sidecar: \$\{\{ steps\.filter\.outputs\.similar-code-sidecar \}\}/u,
  );
  assert.match(indentedBlock(workflow, "ci-ok", 2), /needs: \[[^\n]*\bsimilar-code-sidecar\b/u);
});

test("CI runs the cloud login credential store tests with a real Secret Service", () => {
  const workflow = readWorkflow(".github/workflows/ci.yml");
  const job = indentedBlock(workflow, "linux-keychain", 2);
  const paths = listedPaths(indentedBlock(workflow, "linux-keychain", 12));
  const script = readFileSync("scripts/linux-keychain-test.sh", "utf8");

  assert.match(job, /apt-get install [^\n]*\bdbus gnome-keyring libsecret-tools\b/u);
  assert.match(job, /run: sh scripts\/linux-keychain-test\.sh$/mu);
  assert.match(job, /needs\.changes\.outputs\.linux-keychain == 'true'/u);
  assert.match(job, /persist-credentials: false/u);
  // The Secret Service test is ignored by default, so only this job runs it.
  assert.match(script, /--ignored --exact "\$SECRET_SERVICE_TEST"/u);
  assert.match(script, /unset DBUS_SESSION_BUS_ADDRESS/u);
  for (const path of [
    "crates/connect/src/cloud/credentials.rs",
    "crates/cli/tests/integration/cloud_login_linux_keychain_tests.rs",
    "crates/cli/tests/integration/main.rs",
    "crates/cli/tests/common/**",
    "scripts/linux-keychain-test.sh",
  ]) {
    assert.ok(paths.includes(path), `the linux-keychain filter must list ${path}`);
  }
  assert.match(
    indentedBlock(workflow, "outputs", 4),
    /linux-keychain: \$\{\{ steps\.filter\.outputs\.linux-keychain \}\}/u,
  );
  assert.match(indentedBlock(workflow, "ci-ok", 2), /needs: \[[^\n]*\blinux-keychain\b/u);
});

test("CI replays the caches of the merge base when a pull request changes cached facts", () => {
  const workflow = readWorkflow(".github/workflows/ci.yml");
  const job = indentedBlock(workflow, "cache-replay", 2);
  const paths = listedPaths(indentedBlock(workflow, "cache-replay", 12));

  // A comparison with the base catches what main cannot catch one commit
  // later, so the job runs on pull requests only.
  assert.match(
    job,
    /^ {4}if: github\.event_name == 'pull_request' && needs\.changes\.outputs\.cache-replay == 'true'$/mu,
  );
  assert.match(job, /^ {4}runs-on: ubuntu-26\.04$/mu);
  assert.match(job, /persist-credentials: false/u);
  // The merge base needs the full history of the head and the base.
  assert.match(job, /ref: \$\{\{ github\.event\.pull_request\.head\.sha \}\}\n\s+fetch-depth: 0/u);
  assert.match(job, /BASE_SHA: \$\{\{ github\.event\.pull_request\.base\.sha \}\}/u);
  assert.match(job, /uses: \.\/\.github\/actions\/setup-rust\n\s+with:\n\s+shared-key: check\n/u);
  assert.doesNotMatch(job, /save-if: 'true'/u);
  assert.match(job, /node benchmarks\/download-fixtures\.mjs --only fastify,vue-core$/mu);
  assert.match(
    job,
    /node scripts\/compare-binaries\.mjs --cache-replay --base-ref "\$MERGE_BASE"[\s\S]*--project benchmarks\/fixtures\/real-world\/fastify[\s\S]*--project benchmarks\/fixtures\/real-world\/vue-core/u,
  );
  // The replay output goes through tee, so the step needs pipefail to fail.
  assert.match(
    job,
    /run: \|\n\s+set -euo pipefail\n\s+mkdir -p target\n\s+node scripts\/compare-binaries\.mjs --cache-replay/u,
  );
  assert.match(job, /- name: Upload the replay output\n\s+if: failure\(\)/u);
  assert.match(job, /- name: Explain the failure\n\s+if: failure\(\)/u);
  // The filter is exact: a wider filter runs two builds for a change that
  // the replay cannot judge.
  assert.deepEqual(paths, [
    "crates/extract/src/**",
    "crates/graph/src/**",
    "crates/types/src/**",
    "crates/core/src/package_credits.rs",
    "crates/core/src/plugins/**",
    "crates/config/src/config/resolution.rs",
    "scripts/compare-binaries.mjs",
    "scripts/lib/worktree.mjs",
  ]);
  assert.match(job, /^ {4}needs: changes$/mu);
  assert.doesNotMatch(job, /continue-on-error/u);
  // A failed merge-base command fails its own step.
  assert.match(
    job,
    /sha=\$\(git merge-base HEAD "\$BASE_SHA"\)\n\s+echo "sha=\$sha" >> "\$GITHUB_OUTPUT"/u,
  );
  // Only a STALE line gets the cache version advice.
  assert.match(job, /if grep -q -E '\^STALE ' target\/cache-replay\.log/u);
  // Each cache version constant lives under a filtered path.
  for (const file of ["crates/extract/src/cache/types.rs", "crates/graph/src/cache/mod.rs"]) {
    assert.ok(matchesListedPath(paths, file), `the cache-replay filter must match ${file}`);
  }
  assert.match(
    indentedBlock(workflow, "outputs", 4),
    /cache-replay: \$\{\{ steps\.filter\.outputs\.cache-replay \}\}/u,
  );
  assert.match(indentedBlock(workflow, "ci-ok", 2), /needs: \[[^\n]*\bcache-replay\b/u);
});

test("the Linux keychain script fails when a test name matches no test", (t) => {
  const bin = mkdtempSync(join(tmpdir(), "fallow-linux-keychain-"));
  t.after(() => rmSync(bin, { recursive: true, force: true }));
  // Stubs for the tools that the `--in-session` part calls. The cargo stub
  // prints the summary line of a test run with the given count.
  writeFileSync(join(bin, "gnome-keyring-daemon"), "#!/bin/sh\ncat >/dev/null\n", { mode: 0o755 });
  writeFileSync(
    join(bin, "cargo"),
    '#!/bin/sh\necho "test result: ok. $PASSED passed; 0 failed; 0 ignored"\n',
    { mode: 0o755 },
  );
  const run = (passed) =>
    runProcess("sh", ["scripts/linux-keychain-test.sh", "--in-session"], {
      encoding: "utf8",
      env: { ...process.env, PATH: `${bin}:${process.env.PATH}`, PASSED: passed },
    });

  const renamed = run("0");
  assert.equal(renamed.status, 1, renamed.stderr);
  assert.match(renamed.stderr, /no test ran for/u);
  const matched = run("1");
  assert.equal(matched.status, 0, matched.stderr);
});

test("the check job runs the end-to-end mutation tests instead of a skip", () => {
  const workflow = readWorkflow(".github/workflows/ci.yml");
  const checkJob = indentedBlock(workflow, "check", 2);
  const rustPaths = listedPaths(indentedBlock(workflow, "rust", 12));
  const install = checkJob.indexOf(
    "npm ci --prefix tools/mutation-runner --no-audit --no-fund --ignore-scripts",
  );
  const bun = checkJob.indexOf("uses: oven-sh/setup-bun@");
  const tests = checkJob.indexOf("name: Run tests");

  assert.ok(install > 0, "the check job must install the mutation runner dependencies");
  assert.ok(bun > 0, "the check job must install Bun for the bun-test end-to-end test");
  assert.ok(install < tests && bun < tests, "the installs must come before the tests");
  // Without the env var, a missing install skips each test and CI stays green.
  assert.match(
    checkJob,
    /FALLOW_MUTATION_E2E_REQUIRED: '1'\n\s+run: bash scripts\/hostile-host\.sh -- cargo nextest run --profile ci --workspace/u,
  );
  for (const file of [
    "tools/mutation-runner/src/companion.mjs",
    "tools/mutation-runner/package.json",
    "tools/mutation-runner/package-lock.json",
    "tools/mutation-runner/test/fixtures/vitest-basic/vitest.config.mjs",
    "crates/mutation-runner/src/mutation/e2e_tests.rs",
  ]) {
    assert.ok(matchesListedPath(rustPaths, file), `the rust filter must include ${file}`);
  }
});

test("mise.toml follows the tool versions that CI pins", () => {
  const mise = readFileSync("mise.toml", "utf8");
  const workflowDir = ".github/workflows";
  const workflows = readdirSync(workflowDir)
    .filter((file) => file.endsWith(".yml"))
    .map((file) => [file, readWorkflow(join(workflowDir, file))]);
  const miseVersion = (tool) =>
    mise.match(new RegExp(`^"?(?:[^"=\\s]*[:/])?${tool}"? *= *"([^"]+)"`, "mu"))?.[1];

  const nodeVersion = miseVersion("node");
  assert.ok(nodeVersion, "mise.toml must pin node");
  // A version from an expression comes from another source of truth, such as
  // the runtime floors of the mutation runner protocol.
  const ciNodeVersions = Array.from(
    readWorkflow(join(workflowDir, "ci.yml")).matchAll(/node-version: ['"]?(?!\$\{\{)([^'"\s]+)/gu),
    (match) => match[1],
  );
  assert.ok(ciNodeVersions.length > 0, "ci.yml must set up node");
  for (const version of ciNodeVersions) {
    assert.equal(nodeVersion, version, "mise.toml node must match ci.yml setup-node");
  }

  // The contributor pnpm is the pnpm of the root tools, the extension, and CI.
  const pnpmVersion = miseVersion("pnpm");
  assert.ok(pnpmVersion, "mise.toml must pin pnpm");
  const rootPackage = JSON.parse(readFileSync("package.json", "utf8"));
  // A caret range keeps any pnpm 11 at or above the mise pin usable.
  assert.equal(rootPackage.engines.pnpm, `^${pnpmVersion}`);
  const extensionPackage = JSON.parse(readFileSync("editors/vscode/package.json", "utf8"));
  assert.equal(extensionPackage.packageManager, `pnpm@${pnpmVersion}`);
  for (const file of ["ci.yml", "commitlint.yml", "contributors.yml"]) {
    const workflow = readWorkflow(join(workflowDir, file));
    const versions = Array.from(
      workflow.matchAll(
        /uses: pnpm\/action-setup@[0-9a-f]{40}[^\n]*\n\s+with:\n\s+version: (\S+)/gu,
      ),
      (match) => match[1],
    );
    assert.ok(versions.length > 0, `${file} must set up pnpm`);
    assert.equal(
      versions.length,
      workflow.match(/uses: pnpm\/action-setup@/gu).length,
      `${file} has a pnpm/action-setup step whose version this test cannot read`,
    );
    for (const version of versions) {
      assert.equal(version, pnpmVersion, `${file} pnpm must match mise.toml`);
    }
  }

  // A tool that CI installs at an exact version must have that version in mise.toml.
  for (const [file, workflow] of workflows) {
    for (const [, tool, version] of workflow.matchAll(/^\s+tool: ([\w-]+)@([\w.-]+)$/gmu)) {
      const pinned = miseVersion(tool);
      if (pinned === undefined) continue;
      assert.equal(pinned, version, `${file} pins ${tool}@${version}; mise.toml has ${pinned}`);
    }
  }
});

const PGO_CONFIG_FLAG = "--config target/pgo-profile/pgo.toml";
// The instrumented build skips LTO through rustflags only. Cargo hashes the
// profile LTO value into the crate symbol names, so a profile override makes
// the profile match almost no function.
const PGO_GENERATE_RUSTFLAGS =
  "rustflags = ['-Cprofile-generate=/tmp/pgo-raw', '-Clto=off', '-Clinker-plugin-lto=no'%s]";
const PROFILE_LTO_OVERRIDE = /profile\.release\.lto|CARGO_PROFILE_RELEASE_LTO/u;
const PGO_RUST_BINARY_PACKAGES = ["fallow-cli", "fallow-lsp", "fallow-mcp", "fallow-multicall"];
const SECOND_BUILD_CHECK =
  /unexpected="\$\(grep -E '\^ \+Compiling ' target\/pgo-profile\/link\.log \| grep -vE '\^ \+Compiling fallow-\(lsp\|mcp\) v' \|\| true\)"\n\s+if \[ -n "\$unexpected" \]; then\n(?:\s+echo .*\n)+\s+exit 1\n\s+fi\n/u;
const RELEASE_CONTAINER = /container: rust:1\.97\.1-bullseye@sha256:[0-9a-f]{64}/u;
// A profile matches only a build for the same target on the same runner and
// container, so each PGO target has a training leg that mirrors its build leg.
// A cross-compiled leg runs its instrumented binary on `trainOs`. pgo-validate
// runs on pull requests, so it covers only the legs with `validated: true`.
const PGO_LEGS = [
  {
    target: "x86_64-unknown-linux-gnu",
    os: "ubuntu-26.04",
    container: RELEASE_CONTAINER,
    validated: true,
  },
  { target: "aarch64-apple-darwin", os: "macos-latest", container: null, validated: true },
  { target: "x86_64-apple-darwin", os: "macos-latest", container: null },
  { target: "x86_64-unknown-linux-musl", os: "ubuntu-26.04", container: null },
  {
    target: "aarch64-unknown-linux-gnu",
    os: "ubuntu-26.04",
    container: RELEASE_CONTAINER,
    trainOs: "ubuntu-24.04-arm",
  },
  { target: "x86_64-pc-windows-msvc", os: "windows-latest", container: null },
];
const PGO_VALIDATED_LEGS = PGO_LEGS.filter((leg) => leg.validated);
const PGO_FIXTURE_KEY =
  /key: pgo-train-fixtures-[^\n]*runner\.os[^\n]*runner\.arch[^\n]*hashFiles\('benchmarks\/download-fixtures\.mjs'\)/u;

const cargoRunLines = (job) =>
  Array.from(job.matchAll(/^\s+(?:run: )?(cargo (?:build|zigbuild)\b.*)$/gmu), (match) => match[1]);

const workflowSteps = (job) => job.split(/^\s{6}- (?=name: |uses: )/mu).slice(1);

const matrixEntries = (job) =>
  job
    .split(/^\s{4}steps:/mu)[0]
    .split(/^\s{10}- /mu)
    .slice(1);

/** Maps each job name of a workflow to its block. */
const workflowJobs = (workflow) => {
  const jobs = indentedBlock(workflow, "jobs", 0);
  const names = Array.from(jobs.matchAll(/^ {2}([\w-]+):$/gmu), (match) => match[1]);
  return Object.fromEntries(names.map((name) => [name, indentedBlock(jobs, name, 2)]));
};

const matrixEntry = (job, target) =>
  matrixEntries(job).find((entry) => new RegExp(`target: ${target}\\n`, "u").test(entry));

// A crate can declare a build dependency for `cfg(unix)` only, and Cargo
// resolves build dependencies for the host. The SBOM tree must therefore run
// on a host of the same family as the build of its target, or the check of the
// SBOM sees crates that the build never compiles.
const hostFamily = (os) => (os.startsWith("windows") ? "windows" : "unix");

test("each release SBOM runs on a host of the same family as the build of its target", () => {
  const workflow = readWorkflow(".github/workflows/release.yml");
  const sbom = indentedBlock(workflow, "sbom", 2);
  const build = indentedBlock(workflow, "build", 2);
  assert.match(sbom, /runs-on: \$\{\{ matrix\.os \}\}/u);
  const legs = matrixEntries(sbom);
  assert.ok(legs.length > 0, "the SBOM job has matrix legs");
  for (const leg of legs) {
    const target = leg.match(/target: (\S+)/u)?.[1];
    const sbomOs = leg.match(/os: (\S+)/u)?.[1];
    assert.ok(target && sbomOs, `the SBOM leg names its target and os: ${leg}`);
    const buildOs = matrixEntry(build, target)?.match(/os: (\S+)/u)?.[1];
    assert.ok(buildOs, `the build job has a leg for ${target}`);
    assert.equal(
      hostFamily(sbomOs),
      hostFamily(buildOs),
      `the SBOM of ${target} runs on ${sbomOs}, but the build runs on ${buildOs}`,
    );
  }
});

test("release builds every Rust binary with the PGO config and nothing else", () => {
  const workflow = readWorkflow(".github/workflows/release.yml");
  const build = indentedBlock(workflow, "build", 2);
  const buildNapi = indentedBlock(workflow, "build-napi", 2);
  const runs = cargoRunLines(build);
  const binaryRuns = runs.filter((run) => /-p fallow-(?:cli|lsp|mcp|multicall)\b/u.test(run));
  const otherRuns = runs.filter((run) => !binaryRuns.includes(run));
  const napiSteps = workflowSteps(buildNapi).filter((step) => /napi build/u.test(step));
  // Every binary compiles C on musl (mimalloc, plus QuickJS in MCP and
  // multicall). The glibc cross-gcc cannot link C into an aarch64 musl binary.
  const aarch64MuslSteps = workflowSteps(build).filter(
    (step) =>
      /if: matrix\.target == 'aarch64-unknown-linux-musl'/u.test(step) &&
      /-p fallow-(?:cli|lsp|mcp|multicall)\b/u.test(step),
  );
  assert.equal(aarch64MuslSteps.length, 1);
  for (const step of aarch64MuslSteps) {
    assert.match(step, /\bcargo zigbuild\b/u, "aarch64-musl C code needs zig");
    assert.doesNotMatch(step, /CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER/u);
  }
  const packagesOf = (run) => Array.from(run.matchAll(/-p (fallow-[a-z]+)/gu), (match) => match[1]);
  const binsOf = (run) => Array.from(run.matchAll(/--bin (\S+)/gu), (match) => match[1]);
  const [multicallRun, linkRun] = binaryRuns.filter((run) => /^cargo build\b/u.test(run));
  const [zigMulticallRun, zigLinkRun] = binaryRuns.filter((run) => /^cargo zigbuild\b/u.test(run));

  // Two builds per leg (including aarch64-musl): fallow-multicall builds first
  // so shared workspace crates compile once (and match the PGO training build
  // on PGO legs). The second build names the same packages for the same
  // features, but it links only the two server binaries.
  assert.equal(binaryRuns.length, 4);
  assert.deepEqual(packagesOf(multicallRun), ["fallow-multicall"]);
  assert.match(multicallRun, /pgo-build-log\.mjs target\/pgo-profile\/build\.log$/u);
  assert.deepEqual(packagesOf(linkRun), PGO_RUST_BINARY_PACKAGES);
  assert.match(linkRun, /\$\{LINK_JOBS:\+-j "\$LINK_JOBS"\}/u);
  assert.match(linkRun, /pgo-build-log\.mjs target\/pgo-profile\/link\.log$/u);
  for (const run of [linkRun, zigLinkRun]) {
    assert.deepEqual(binsOf(run), ["fallow-lsp", "fallow-mcp"]);
  }
  const buildSteps = workflowSteps(build).filter((step) => /-p fallow-multicall\b/u.test(step));
  assert.equal(buildSteps.length, 2);
  for (const step of buildSteps) {
    assert.match(step, /set -euo pipefail/u);
    assert.match(step, /CARGO_TERM_COLOR: never/u, "the check reads uncolored Cargo output");
    assert.match(step, SECOND_BUILD_CHECK, "the second build may compile only the servers");
  }
  assert.deepEqual(packagesOf(zigMulticallRun), ["fallow-multicall"]);
  assert.deepEqual(packagesOf(zigLinkRun).toSorted(), PGO_RUST_BINARY_PACKAGES);
  assert.match(zigLinkRun, /-j 1 2>&1 \| tee target\/pgo-profile\/link\.log$/u);
  assert.deepEqual(
    [...new Set(binaryRuns.flatMap((run) => run.match(/fallow-[a-z]+/gu)))].toSorted(),
    PGO_RUST_BINARY_PACKAGES,
  );
  for (const run of binaryRuns) {
    assert.ok(run.includes(PGO_CONFIG_FLAG), `${run} must read the PGO config`);
  }
  assert.equal(otherRuns.length, 2, "the similar-code provider builds twice");
  for (const run of otherRuns) {
    assert.match(run, /tools\/similar-code-sidecar\/Cargo\.toml/u);
    assert.doesNotMatch(run, /pgo|profile-use/u, "the similar-code provider must not get PGO");
  }
  assert.equal(napiSteps.length, 2, "the NAPI addon builds with cargo-zigbuild on aarch64-musl");
  for (const step of napiSteps) {
    assert.doesNotMatch(step, /pgo|profile-use/u, "the NAPI addon must not get PGO");
    assert.doesNotMatch(step, /CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER/u);
  }
  const aarch64MuslNapiSteps = napiSteps.filter((step) =>
    /if: matrix\.target == 'aarch64-unknown-linux-musl'/u.test(step),
  );
  assert.equal(aarch64MuslNapiSteps.length, 1);
  assert.match(aarch64MuslNapiSteps[0], /--cross-compile\b/u);
});

// The fallow-multicall link of an ARM64 Linux leg needs more memory than the
// runner has. Without the swap file, the leg passes or fails by the runner.
test("only the ARM64 Linux release builds add swap, before the first Cargo call", () => {
  const { jobs } = readParsedWorkflow(".github/workflows/release.yml");
  const { build } = jobs;
  const swapTargets = ["aarch64-unknown-linux-gnu", "aarch64-unknown-linux-musl"];
  const swapCondition = "contains(matrix.target, 'aarch64-unknown-linux')";
  const legs = build.strategy.matrix.include;
  const selected = legs.filter(({ target }) => target.includes("aarch64-unknown-linux"));
  assert.deepEqual(selected.map(({ target }) => target).toSorted(), swapTargets);

  const swaponSteps = build.steps.filter(({ run }) => /\bswapon\b/u.test(run ?? ""));
  const report = build.steps.find(({ run }) => /memory\.swap\.peak/u.test(run ?? ""));
  assert.ok(report, "the memory report step must exist");
  const swapSteps = swaponSteps.filter((step) => step !== report);
  assert.equal(swapSteps.length, 1, "one step adds swap");
  const [swap] = swapSteps;
  assert.equal(swap.if, swapCondition);
  assert.equal(swap["continue-on-error"], undefined, "a leg without swap must fail");
  assert.match(swap.run, /^set -euo pipefail\n/u);
  assert.doesNotMatch(swap.run, /\|\|/u, "a failed swap command must fail the step");
  assert.match(swap.run, /fallocate -l 16G "\$swap_file"/u);
  // setup-rust makes the first Cargo call.
  const firstCargo = build.steps.findIndex(
    ({ run, uses }) => /\bcargo\b/u.test(run ?? "") || uses === "./.github/actions/setup-rust",
  );
  assert.ok(firstCargo !== -1 && build.steps.indexOf(swap) < firstCargo);

  assert.equal(report.if, `${swapCondition} && (success() || failure())`);
  assert.doesNotMatch(
    report.run.replaceAll(/\bswapon --show\b/gu, ""),
    /\bswapon\b/u,
    "the report step only reads swap state",
  );
  const lastCargo = build.steps.findLastIndex(({ run }) => /\bcargo \w*build\b/u.test(run ?? ""));
  assert.ok(build.steps.indexOf(report) > lastCargo, "the report follows the last build");

  // `swapon` needs these two options in a container. No other leg or job gets
  // container options.
  assert.deepEqual(build.container, {
    image: "${{ matrix.container }}",
    options: "${{ matrix.container_options }}",
  });
  assert.deepEqual(
    legs
      .filter((leg) => "container_options" in leg)
      .map((leg) => [leg.target, leg.container_options]),
    [["aarch64-unknown-linux-gnu", "--cap-add SYS_ADMIN --security-opt seccomp=unconfined"]],
  );
  for (const [name, job] of Object.entries(jobs)) {
    if (name === "build") continue;
    const containers = [job.container, ...Object.values(job.services ?? {})];
    for (const container of containers) {
      assert.equal(container?.options, undefined, `${name} must not set container options`);
    }
    assert.doesNotMatch(
      JSON.stringify(job),
      /--privileged|--cap-add|--security-opt|\bswapon\b/u,
      `${name} must not add a container privilege or swap`,
    );
  }
});

const PGO_TRAIN_ACTION = ".github/actions/pgo-train/action.yml";

/** Returns the steps of a composite action. */
const actionSteps = (action) => action.split(/^\s{4}- (?=name: |uses: )/mu).slice(1);

test("the PGO training action trains one target as the release build needs", () => {
  const action = readWorkflow(PGO_TRAIN_ACTION);
  const steps = actionSteps(action);
  const step = (name) => steps.find((candidate) => candidate.startsWith(`name: ${name}\n`));

  assert.match(action, /components: llvm-tools/u);
  assert.ok(
    action.includes(PGO_GENERATE_RUSTFLAGS),
    "the instrumented build must skip LTO through rustflags",
  );
  assert.doesNotMatch(
    action,
    PROFILE_LTO_OVERRIDE,
    "a profile LTO override breaks the profile match",
  );
  // Without this linker, the profile of a macOS leg has no record for unused
  // functions, and the profile match check counts each of them.
  assert.match(
    action,
    /\*-apple-darwin\) linker=", '-Clinker=\$\{PWD\}\/\.github\/actions\/pgo-train\/link-keep-unused\.sh'" ;;/u,
  );
  // This flag also changes the functions that rustc generates.
  assert.doesNotMatch(action, /link-dead-code/u);
  assert.match(action, /-p fallow-multicall --config target\/pgo-generate\.toml/u);
  assert.match(action, /scripts\/pgo-train\.sh/u);
  assert.match(action, /download-fixtures\.mjs --only preact,fastify,zod,vue-core,svelte/u);
  // node_modules of the fixtures hold native packages for one OS and CPU.
  assert.match(action, PGO_FIXTURE_KEY);
  // A composite action cannot read secrets. Keep it free of credentials.
  assert.doesNotMatch(action, /secrets\.|github\.token|id-token/u);
  // Only the profile leaves a training runner, plus the instrumented binary
  // of a cross-compiled leg. A `fallow-` artifact would become a release asset.
  assert.deepEqual(
    Array.from(action.matchAll(/^\s+name: (.+)\n\s+path: (.+)$/gmu), (m) => [m[1], m[2]]),
    [
      ["pgo-instrumented-${{ inputs.target }}", "target/pgo-instrumented"],
      [
        "pgo-instrumented-${{ inputs.target }}",
        "target/${{ inputs.target }}/release/fallow-multicall",
      ],
      ["pgo-profile-${{ inputs.target }}", "pgo-profile/fallow.profdata"],
    ],
  );
  const instrumentedUpload = step("Upload instrumented binary for cross training");
  assert.match(instrumentedUpload, /if: inputs\.stage == 'build'\n/u);
  assert.match(instrumentedUpload, /retention-days: 1\n/u);
  assert.match(step("Download instrumented binary"), /if: inputs\.stage == 'train'\n/u);
  for (const name of ["Train PGO profile", "Fetch training fixtures", "Upload PGO profile"]) {
    assert.match(step(name), /if: inputs\.stage != 'build'\n/u, `${name} skips the build stage`);
  }
  const instrumentedBuild = step("Build instrumented multicall binary");
  assert.match(instrumentedBuild, /if: inputs\.stage != 'train'\n/u);
  assert.match(
    instrumentedBuild,
    /CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER: aarch64-linux-gnu-gcc/u,
  );
  assert.match(
    instrumentedBuild,
    /if \[ "\$FALLOW_TARGET" = aarch64-unknown-linux-gnu \]; then\n\s+export CARGO_BUILD_JOBS=1/u,
    "the instrumented build must link as its build leg does",
  );
  // An unknown stage would skip every step and pass without a profile.
  assert.match(step("Check PGO training inputs"), /build-and-train \| build \| train\) ;;/u);
});

/** Returns the `with` inputs of the one pgo-train call in a job. */
const pgoTrainCall = (job) => {
  const calls = workflowSteps(job).filter((step) =>
    /uses: \.\/\.github\/actions\/pgo-train\n/u.test(step),
  );
  assert.equal(calls.length, 1, "the job calls the PGO training action once");
  return calls[0];
};

test("release trains one PGO profile per PGO target and can build without it", () => {
  const workflow = readWorkflow(".github/workflows/release.yml");
  const dispatch = indentedBlock(workflow, "workflow_dispatch", 2);
  const profileJob = indentedBlock(workflow, "pgo-profile", 2);
  const build = indentedBlock(workflow, "build", 2);
  const steps = workflowSteps(build);
  const resolve = steps.find((step) => step.startsWith("name: Resolve PGO"));
  const match = steps.find((step) => step.startsWith("name: Check that the PGO profile matches"));
  const combined = steps.find((step) => step.startsWith("name: Build Rust release binaries"));

  assert.match(dispatch, /pgo:\n(?:\s{8}.*\n)*?\s{8}default: true\n\s{8}type: boolean/u);
  assert.match(profileJob, /needs: \[release-context, pgo-plan\]\n/u);
  assert.match(indentedBlock(workflow, "pgo-plan", 2), /PGO_INPUT: \$\{\{ inputs\.pgo \}\}/u);
  assert.doesNotMatch(profileJob, /^\s+id-token: write$|^\s+\w+: write$|secrets\.|environment:/mu);
  const profileTrain = pgoTrainCall(profileJob);
  assert.match(profileTrain, /target: \$\{\{ matrix\.target \}\}\n/u);
  assert.match(
    profileTrain,
    /stage: \$\{\{ matrix\.train_os && 'build' \|\| 'build-and-train' \}\}\n/u,
  );

  const trainLegs = matrixEntries(profileJob);
  const pgoBuildLegs = matrixEntries(build).filter((entry) => /pgo_profile: true/u.test(entry));
  const crossJob = indentedBlock(workflow, "pgo-profile-cross", 2);
  assert.equal(trainLegs.length, PGO_LEGS.length);
  assert.equal(pgoBuildLegs.length, PGO_LEGS.length, "only the trained targets get a profile");
  assert.equal(
    matrixEntries(crossJob).length,
    PGO_LEGS.filter((leg) => leg.trainOs).length,
    "one cross training leg per cross-compiled PGO target",
  );
  for (const leg of PGO_LEGS) {
    const train = matrixEntry(profileJob, leg.target);
    const buildLeg = matrixEntry(build, leg.target);
    assert.ok(train, `${leg.target} needs a training leg`);
    assert.match(buildLeg, /pgo_profile: true/u);
    assert.equal(train.match(/train_os: (.+)/u)?.[1], leg.trainOs);
    if (leg.trainOs) {
      const cross = matrixEntry(crossJob, leg.target);
      assert.ok(cross, `${leg.target} needs a cross training leg`);
      assert.match(cross, new RegExp(`os: ${leg.trainOs}\\n`, "u"));
    }
    for (const entry of [train, buildLeg]) {
      assert.match(entry, new RegExp(`os: ${leg.os}\\n`, "u"));
      if (leg.container) {
        assert.match(entry, leg.container);
      } else {
        assert.doesNotMatch(entry, /container:/u);
      }
    }
    assert.equal(
      train.match(/container: (.+)/u)?.[1],
      buildLeg.match(/container: (.+)/u)?.[1],
      `${leg.target} must train in the container of its build leg`,
    );
  }

  assert.match(crossJob, /needs: pgo-profile\n/u);
  assert.match(pgoTrainCall(crossJob), /stage: train\n/u);
  // In `off` and `reuse` mode the job must do no work, or a missing artifact
  // fails it and skips the build job.
  for (const step of workflowSteps(crossJob)) {
    assert.match(step, /if: needs\.pgo-profile\.outputs\.mode == 'train'\n/u);
  }
  assert.match(crossJob, /permissions:\n\s+contents: read\n/u);
  assert.doesNotMatch(crossJob, /^\s+\w+: write$|secrets\./mu);
  assert.doesNotMatch(crossJob, /environment:/u);
  // The instrumented binary must reach no job but the cross training job.
  for (const [job, source] of Object.entries(workflowJobs(workflow))) {
    if (job === "pgo-profile" || job === "pgo-profile-cross") continue;
    const block = source
      .split("\n")
      .filter((line) => !isIgnoredLine(line))
      .join("\n");
    assert.doesNotMatch(block, /pgo-instrumented/u, `${job} must not read the instrumented binary`);
    assert.doesNotMatch(block, /actions\/pgo-train/u, `${job} must not train a profile`);
    // A download without a name or a pattern gets every artifact of the run.
    for (const step of workflowSteps(block).filter((s) => /actions\/download-artifact@/u.test(s))) {
      assert.match(step, /^\s+(?:name|pattern): /mu, `${job} downloads every artifact`);
    }
    for (const [, pattern] of block.matchAll(/^\s+pattern: (.+)$/gmu)) {
      const prefix = pattern.replace(/\*.*$/u, "");
      for (const internal of ["pgo-instrumented-", "pgo-staged-profiles"]) {
        assert.ok(
          !internal.startsWith(prefix),
          `${job} downloads ${pattern}, which matches the internal ${internal} artifact`,
        );
      }
    }
  }

  assert.match(
    build,
    /name: pgo-profile-\$\{\{ matrix\.target \}\}\n\s+path: target\/pgo-profile/u,
  );
  assert.match(
    build,
    /if: needs\.pgo-profile\.outputs\.enabled == 'true' && matrix\.pgo_profile\n/u,
  );
  assert.ok(resolve, "the build job must resolve the PGO flags");
  assert.match(resolve, /PGO_ENABLED: \$\{\{ needs\.pgo-profile\.outputs\.enabled \}\}/u);
  assert.match(resolve, /PGO_PROFILE_LEG: \$\{\{ matrix\.pgo_profile && 'true' \|\| 'false' \}\}/u);
  assert.match(
    resolve,
    /\[target\.%s\]\\nrustflags = \['-Cprofile-use=%s', '-Cllvm-args=-pgo-warn-missing-function'\]/u,
  );
  assert.match(resolve, /PGO is off for this release/u);
  assert.match(resolve, /No PGO profile for/u);
  assert.ok(combined, "one step builds the Rust binaries");
  assert.match(combined, /shell: bash/u);
  assert.match(combined, /set -euo pipefail/u);
  assert.match(combined, /LINK_JOBS: \$\{\{ runner\.os == 'macOS' && '1' \|\| '' \}\}/u);
  // The grep below reads plain `Compiling` lines, so the step turns off color.
  assert.match(combined, /CARGO_TERM_COLOR: never/u);
  // A crate other than the two server binaries in the second build means
  // another feature set, so the binaries would not get the profile.
  assert.match(combined, SECOND_BUILD_CHECK);
  assert.ok(match, "the build job must check that the profile matches the build");
  assert.match(match, /if: needs\.pgo-profile\.outputs\.enabled == 'true' && matrix\.pgo_profile/u);
  assert.match(match, /pgo-profile-match\.mjs/u);
  assert.match(match, /--log target\/pgo-profile\/build\.log/u);
  assert.match(build, /components: \$\{\{ matrix\.pgo_profile && 'llvm-tools' \|\| '' \}\}/u);
  assert.match(build, /name: Verify release binaries carry no PGO instrumentation/u);
  assert.match(build, /grep -qa LLVM_PROFILE_FILE/u);
});

test("release reuses the PGO profiles of the release pull request only through the plan", () => {
  const workflow = readWorkflow(".github/workflows/release.yml");
  const plan = indentedBlock(workflow, "pgo-plan", 2);
  const profileJob = indentedBlock(workflow, "pgo-profile", 2);
  const steps = workflowSteps(profileJob);
  const step = (name) => steps.find((candidate) => candidate.startsWith(`name: ${name}\n`));

  const planSteps = workflowSteps(plan);
  const planStep = (name) => planSteps.find((candidate) => candidate.startsWith(`name: ${name}\n`));

  // The plan only reads runs, artifacts and commits.
  assert.match(plan, /if: \$\{\{ !inputs\.auth_check \}\}\n/u);
  assert.match(plan, /^ {4}needs: release-context$/mu);
  assert.match(
    plan,
    /permissions:\n\s+contents: read\n(?:\s+#.*\n)*\s+actions: read\n\s+outputs:/u,
  );
  assert.doesNotMatch(plan, /^\s+\w+: write$|environment:/mu);
  assert.match(
    plan,
    /sparse-checkout: \|\n\s+scripts\/pgo-release-plan\.mjs\n\s+scripts\/release-channel\.mjs\n\s+sparse-checkout-cone-mode: false\n/u,
  );
  assert.match(plan, /--sha "\$GITHUB_SHA"/u);
  assert.match(plan, /--tag "\$TAG_NAME"/u);
  assert.match(plan, /--wait-minutes 75\b/u);
  assert.match(plan, /--stage-dir "\$RUNNER_TEMP\/pgo-staged"\n/u);

  // The plan stages the profiles in this run before it reports `reuse`. A
  // failed upload gives `train`, so the build never waits on a lost profile.
  const stage = planStep("Upload staged PGO profiles");
  assert.ok(stage, "the plan uploads the staged profiles");
  assert.match(stage, /id: stage\n/u);
  assert.match(stage, /if: steps\.plan\.outputs\.mode == 'reuse'\n/u);
  assert.match(stage, /continue-on-error: true\n/u);
  assert.match(
    stage,
    /name: pgo-staged-profiles\n\s+path: \$\{\{ runner\.temp \}\}\/pgo-staged\n\s+if-no-files-found: error\n/u,
  );
  const result = planStep("Decide the PGO mode");
  assert.ok(result, "the plan decides the mode after the upload");
  assert.match(result, /UPLOAD_OUTCOME: \$\{\{ steps\.stage\.outcome \}\}/u);
  assert.match(result, /STAGED_ID: \$\{\{ steps\.stage\.outputs\.artifact-id \}\}/u);
  assert.match(
    result,
    /if \[ "\$UPLOAD_OUTCOME" = success \] && \[\[ "\$STAGED_ID" =~ \^\[0-9\]\+\$ \]\]; then\n\s+staged="\$STAGED_ID"\n\s+else\n(?:\s+echo .*\n)\s+mode=train\n/u,
  );
  assert.match(plan, /^ {6}mode: \$\{\{ steps\.result\.outputs\.mode \}\}$/mu);
  assert.match(
    plan,
    /^ {6}staged-artifact-id: \$\{\{ steps\.result\.outputs\.staged-artifact-id \}\}$/mu,
  );
  const planCode = plan
    .split("\n")
    .filter((line) => !isIgnoredLine(line))
    .join("\n");
  const targetLists = Array.from(planCode.matchAll(/--targets (\S+)/gu), (m) => m[1]);
  assert.equal(targetLists.length, 1, "the plan gets one target list");
  assert.deepEqual(
    targetLists[0].split(","),
    PGO_LEGS.map((leg) => leg.target),
    "the plan checks a profile for every PGO leg",
  );
  // The plan can wait 75 min. The job limit must leave room for it.
  assert.ok(Number(plan.match(/timeout-minutes: (\d+)/u)?.[1]) > 75);

  // Only `train` needs the runner and the container of the build leg.
  assert.match(
    profileJob,
    /runs-on: \$\{\{ needs\.pgo-plan\.outputs\.mode == 'train' && matrix\.os \|\| 'ubuntu-26\.04' \}\}\n/u,
  );
  assert.match(
    profileJob,
    /container: \$\{\{ needs\.pgo-plan\.outputs\.mode == 'train' && matrix\.container \|\| '' \}\}\n/u,
  );
  // A leg reads only artifacts of this run, so it needs no `actions: read`.
  assert.match(profileJob, /permissions:\n\s+contents: read\n\s+outputs:/u);
  const resolve = step("Resolve PGO mode");
  assert.match(resolve, /PGO_MODE: \$\{\{ needs\.pgo-plan\.outputs\.mode \}\}/u);
  assert.match(resolve, /\*\)\n\s+echo "::error::Unknown PGO mode/u, "an unknown mode fails");
  assert.match(resolve, /\[\[ ! "\$PGO_STAGED_ID" =~ \^\[0-9\]\+\$ \]\]/u);
  assert.match(pgoTrainCall(profileJob), /if: steps\.mode\.outputs\.mode == 'train'\n/u);

  // Reuse reads the staged set by the artifact ID that pgo-plan uploaded,
  // and stores the profile of this leg under the name that the build job
  // downloads.
  const download = step("Download staged PGO profiles");
  assert.ok(download, "a reuse leg downloads the staged profiles");
  assert.match(download, /if: steps\.mode\.outputs\.mode == 'reuse'\n/u);
  assert.match(
    download,
    /artifact-ids: \$\{\{ needs\.pgo-plan\.outputs\.staged-artifact-id \}\}\n\s+path: pgo-staged\n/u,
  );
  assert.doesNotMatch(
    download,
    /^\s+(?:name|pattern|merge-multiple|run-id|github-token):/mu,
    "the leg reads only the staged artifact of this run",
  );
  const select = step("Select the staged PGO profile");
  assert.match(select, /if: steps\.mode\.outputs\.mode == 'reuse'\n/u);
  assert.match(select, /profile="pgo-staged\/\$\{FALLOW_TARGET\}\/fallow\.profdata"/u);
  assert.match(select, /if \[ ! -s "\$profile" \]; then\n(?:\s+echo .*\n)\s+exit 1\n/u);
  const upload = step("Upload reused PGO profile");
  assert.match(upload, /if: steps\.mode\.outputs\.mode == 'reuse'\n/u);
  assert.match(
    upload,
    /name: pgo-profile-\$\{\{ matrix\.target \}\}\n\s+path: pgo-profile\/fallow\.profdata\n/u,
  );
  // No job downloads an artifact of another run. Only pgo-plan reads one,
  // through the REST API and by artifact ID.
  for (const [job, source] of Object.entries(workflowJobs(workflow))) {
    const downloads = workflowSteps(source).filter((candidate) =>
      /actions\/download-artifact@/u.test(candidate),
    );
    for (const read of downloads) {
      assert.doesNotMatch(
        read,
        /^\s+(?:run-id|github-token|repository): /mu,
        `${job} reads another run`,
      );
    }
  }
});

test("pgo-release-profile trains the release legs on release branches only, without credentials", async () => {
  const { WORKFLOW_FILE } = await import("./pgo-release-plan.mjs");
  const training = readWorkflow(join(".github/workflows", WORKFLOW_FILE));
  const release = readWorkflow(".github/workflows/release.yml");

  // The same legs as release.yml, so a reused profile matches the build.
  for (const job of ["pgo-profile", "pgo-profile-cross"]) {
    assert.deepEqual(
      matrixEntries(indentedBlock(training, job, 2)),
      matrixEntries(indentedBlock(release, job, 2)),
      `${job} legs must equal release.yml`,
    );
    const call = pgoTrainCall(indentedBlock(training, job, 2));
    assert.equal(
      call.replace(/^\s+(?:if|# ).*\n/gmu, "").replace(/\n\s+save-cache: 'false'\n?$/u, "\n"),
      pgoTrainCall(indentedBlock(release, job, 2))
        .replace(/^\s+(?:if|# ).*\n/gmu, "")
        .replace(/\n+$/u, "\n"),
      `${job} must train as release.yml does`,
    );
    // A pull request run must not save a cache that main restores.
    assert.match(call, /save-cache: 'false'\n/u);
  }
  assert.match(indentedBlock(training, "pgo-profile-cross", 2), /needs: pgo-profile\n/u);
  // A fork pull request with the same branch name must not share a group.
  assert.match(
    indentedBlock(training, "concurrency", 0),
    /^ {2}group: pgo-release-profile-\$\{\{ github\.event\.pull_request\.number \|\| github\.ref \}\}$/mu,
  );

  // No credentials: read access only, no environment, no OIDC, no secrets.
  assert.match(training, /^permissions: \{\}$/mu);
  assert.doesNotMatch(training, /secrets\.|github\.token|environment:|id-token|: write$/mu);
  for (const job of Object.values(workflowJobs(training))) {
    assert.match(job, /permissions:\n\s+contents: read\n\s+strategy:/u);
  }
  // Only release branches of this repository train. The head commit is
  // checked out, because the release compares its tree.
  const on = indentedBlock(training, "on", 0);
  assert.deepEqual(
    on.match(/^ {2}([a-z_]+):/gmu).map((line) => line.trim()),
    ["pull_request:", "workflow_dispatch:"],
  );
  assert.deepEqual(listedPaths(indentedBlock(on, "pull_request", 2)), ["CHANGELOG.md"]);
  const gate = indentedBlock(training, "pgo-profile", 2).match(/^ {4}if: (.+)$/mu)?.[1];
  assert.ok(gate, "the training job is gated");
  for (const part of [
    "startsWith(github.head_ref, 'chore/release-v')",
    "github.event.pull_request.head.repo.full_name == github.repository",
    "startsWith(github.ref, 'refs/heads/chore/release-v')",
  ]) {
    assert.ok(gate.includes(part), `the gate needs ${part}`);
  }
  for (const job of ["pgo-profile", "pgo-profile-cross"]) {
    assert.match(
      indentedBlock(training, job, 2),
      /ref: \$\{\{ github\.event\.pull_request\.head\.sha \|\| github\.sha \}\}\n\s+persist-credentials: false/u,
    );
  }
  // The release gate reads only push runs and required workflows.
  assert.doesNotMatch(
    readFileSync("scripts/verify-release-ci.mjs", "utf8"),
    new RegExp(WORKFLOW_FILE, "u"),
  );
});

test("no PGO workflow sets a global RUSTFLAGS that drops the Windows stack flags", () => {
  const config = readFileSync(".cargo/config.toml", "utf8");
  for (const target of ["x86_64-pc-windows-msvc", "aarch64-pc-windows-msvc"]) {
    assert.match(
      config,
      new RegExp(
        `\\[target\\.${target}\\]\\nrustflags = \\["-C", "link-arg=/STACK:16777216"\\]`,
        "u",
      ),
    );
  }
  for (const file of [
    ".github/workflows/release.yml",
    ".github/workflows/pgo-validate.yml",
    ".github/workflows/pgo-release-profile.yml",
    PGO_TRAIN_ACTION,
  ]) {
    const workflow = readWorkflow(file);
    // RUSTFLAGS and CARGO_ENCODED_RUSTFLAGS replace the target rustflags from
    // .cargo/config.toml. Cargo ignores CARGO_BUILD_RUSTFLAGS when a target
    // has rustflags, so the PGO flag would be lost on Windows.
    assert.doesNotMatch(
      workflow,
      // The lookbehind allows CARGO_TARGET_<TRIPLE>_RUSTFLAGS. The optional
      // space catches the pwsh form `$env:RUSTFLAGS = "..."`.
      /(?<![A-Za-z0-9_])(?:RUSTFLAGS|CARGO_ENCODED_RUSTFLAGS|CARGO_BUILD_RUSTFLAGS)\s*[:=]/mu,
      `${file} must not set a global RUSTFLAGS`,
    );
  }
});

test("pgo-validate gates PGO on the held-out fixtures for the PGO paths", async () => {
  const workflow = readWorkflow(".github/workflows/pgo-validate.yml");
  const release = readWorkflow(".github/workflows/release.yml");
  const pullRequest = indentedBlock(workflow, "pull_request", 2);
  const train = indentedBlock(workflow, "train", 2);
  const compare = indentedBlock(workflow, "compare", 2);
  const script = readFileSync("scripts/pgo-train.sh", "utf8");
  const trainFixtures = script.match(/^readonly TRAIN_FIXTURES=\(([^)]+)\)$/mu)?.[1].split(" ");

  assert.deepEqual(listedPaths(pullRequest), [
    "scripts/pgo-train.sh",
    ".github/scripts/pgo-compare.mjs",
    ".github/scripts/pgo-profile-match.mjs",
    ".github/scripts/pgo-build-log.mjs",
    "benchmarks/download-fixtures.mjs",
    ".github/actions/setup-rust/**",
    ".github/actions/pgo-train/**",
    ".cargo/config.toml",
    ".github/workflows/pgo-validate.yml",
    ".github/workflows/release.yml",
    "Cargo.toml",
    "rust-toolchain.toml",
  ]);
  assert.match(workflow, /^ {2}schedule:\n {4}- cron: '40 3 \* \* 0'$/mu);
  // A failed detector leaves the output empty, so only a proven "false" skips.
  const { runInNewContext } = await import("node:vm");
  const trainCondition = train.match(/^ {4}if: \$\{\{ (.+) \}\}$/mu)?.[1];
  // Without always(), a failed detector skips the job.
  assert.ok(trainCondition?.startsWith("always() && !cancelled() && "), "the train job condition");
  const trains = ({ event = "pull_request", actor, author, branch = "", run = "true" }) =>
    runInNewContext(trainCondition, {
      always: () => true,
      cancelled: () => false,
      startsWith: (text, prefix) => text.startsWith(prefix),
      needs: { changes: { outputs: { run } } },
      github: {
        event_name: event,
        actor,
        head_ref: branch,
        event: { pull_request: author && { user: { login: author } } },
      },
    });
  const bot = "dependabot[bot]";
  const cargoBranch = "dependabot/cargo/serde-1.0.0";
  assert.equal(trains({ actor: bot, author: bot, branch: cargoBranch }), false);
  assert.equal(trains({ actor: bot, author: bot, branch: "dependabot/npm/vite-9" }), true);
  // A branch name is the choice of its author, so it proves nothing alone.
  assert.equal(trains({ actor: "other", author: "other", branch: cargoBranch }), true);
  assert.equal(trains({ actor: bot, author: "other", branch: cargoBranch }), true);
  assert.equal(trains({ actor: "maintainer", author: bot, branch: cargoBranch }), true);
  for (const event of ["schedule", "workflow_dispatch"]) {
    // These events carry no pull request.
    assert.equal(trains({ event, actor: bot, branch: cargoBranch }), true, event);
  }
  assert.equal(trains({ actor: "other", author: "other", run: "" }), true);
  assert.equal(trains({ actor: "other", author: "other", run: "false" }), false);
  assert.match(train, /^ {4}needs: changes$/mu);
  assert.match(
    indentedBlock(workflow, "changes", 2),
    /fetch-depth: 0[\s\S]*run: node scripts\/pgo-validate-inputs\.mjs/u,
  );
  const { PGO_PATHS } = await import("./pgo-validate-inputs.mjs");
  assert.deepEqual(listedPaths(pullRequest), PGO_PATHS, "the detector lists the same paths");
  assert.match(workflow, /^ {2}workflow_dispatch:$/mu);
  assert.match(workflow, /^permissions: \{\}$/mu);
  // The gate trains through the action of the release, so a broken action
  // fails here first. An inline trainer would test another path.
  const trainCall = pgoTrainCall(train);
  const releaseCall = pgoTrainCall(indentedBlock(release, "pgo-profile", 2));
  for (const input of ["target", "cache-key"]) {
    const line = new RegExp(`^\\s+${input}: .+$`, "mu");
    assert.equal(
      trainCall.match(line)?.[0],
      releaseCall.match(line)?.[0],
      `${input} of release.yml`,
    );
  }
  assert.match(trainCall, /stage: build-and-train\n/u);
  assert.match(trainCall, /save-cache: 'false'\n/u);
  assert.doesNotMatch(train, /cargo build|pgo-train\.sh|setup-rust/u, "no inline trainer");
  assert.match(
    compare,
    /name: pgo-profile-\$\{\{ matrix\.target \}\}\n\s+path: target\/pgo-profile\n/u,
    "compare reads the profile that the action uploads",
  );
  assert.deepEqual(trainFixtures, ["preact", "fastify", "zod", "vue-core", "svelte"]);
  for (const heldOut of ["query", "vite", "astro"]) {
    assert.ok(!trainFixtures.includes(heldOut), `${heldOut} is a held-out fixture`);
  }
  // The same runners and container as release.yml for the validated targets.
  const releaseProfile = indentedBlock(release, "pgo-profile", 2);
  for (const leg of PGO_VALIDATED_LEGS) {
    const validateTrain = matrixEntry(train, leg.target);
    assert.ok(validateTrain, `${leg.target} needs a training leg`);
    assert.equal(leg.trainOs, undefined, `${leg.target} must train on its build runner`);
    assert.match(validateTrain, new RegExp(`os: ${leg.os}\\n`, "u"));
    assert.equal(
      validateTrain.match(/container: (.+)/u)?.[1],
      matrixEntry(releaseProfile, leg.target).match(/container: (.+)/u)?.[1],
    );
    assert.ok(matrixEntry(compare, leg.target), `${leg.target} needs a compare leg`);
  }
  assert.equal(matrixEntries(train).length, PGO_VALIDATED_LEGS.length);
  assert.equal(matrixEntries(compare).length, PGO_VALIDATED_LEGS.length);
  assert.match(compare, /--only query,vite,astro/u);
  assert.match(compare, /--projects 'query,vite,astro'/u);
  assert.match(compare, /--min-gain 0\.05/u);
  assert.match(compare, /grep -qx 'Gate: pass'/u, "a silent exit 0 must not pass the gate");
  assert.match(compare, /pgo-profile-match\.mjs/u);
  assert.match(compare, /-Cllvm-args=-pgo-warn-missing-function/u);
  assert.match(
    compare,
    /- os: ubuntu-26.04\n\s+target: x86_64-unknown-linux-gnu\n(?:\s+\w+: .*\n)*?\s+gate: true/u,
  );
  assert.equal((compare.match(/gate: true/gu) ?? []).length, 1, "only Linux x64 gates wall time");
  assert.ok(compare.includes(PGO_CONFIG_FLAG), "the PGO build must use the release mechanism");
});

// The Blacksmith selectors are steps of the `changes` job. These helpers read
// one selector step and evaluate expressions that use hyphenated keys.
const changesStep = (workflow, name) => {
  const changes = indentedBlock(workflow, "changes", 2);
  const start = changes.indexOf(`      - name: ${name}\n`);
  assert.ok(start >= 0, `Detect changes must run "${name}"`);
  const next = changes.indexOf("\n      - ", start + 1);
  return changes.slice(start, next === -1 ? undefined : next + 1);
};
const bracketKeys = (expression) => expression.replace(/\.([\w]+-[\w-]+)/g, '["$1"]');
const stepCondition = (step) =>
  bracketKeys(step.match(/        if: >-\n([\s\S]+?)\n        [a-z-]+:/)?.[1].trim() ?? "");

test("Miri falls back to GitHub when runner selection fails or a job is rerun", async () => {
  const { runInNewContext } = await import("node:vm");
  const workflow = readWorkflow(".github/workflows/ci.yml");
  const miri = indentedBlock(workflow, "miri", 2);
  assert.match(miri, /^    needs: changes$/m, "Miri must not wait for a selector job");
  const condition = miri.match(/^    if: (.+)$/m)?.[1];
  assert.match(condition, /always\(\)/, "a failed detection must not skip Miri");
  assert.match(condition, /!cancelled\(\)/);
  const runner = bracketKeys(miri.match(/^    runs-on: \$\{\{ (.+) \}\}$/m)?.[1] ?? "");
  assert.ok(runner, "Miri must select a runner with GitHub fallback");
  const context = {
    github: { run_attempt: 1, event_name: "push" },
    needs: {
      changes: { outputs: { miri: "true", "miri-runner": "blacksmith-4vcpu-ubuntu-2404" } },
    },
    always: () => true,
    cancelled: () => false,
  };
  assert.equal(runInNewContext(condition, context), true);
  assert.equal(runInNewContext(runner, context), "blacksmith-4vcpu-ubuntu-2404");
  context.needs.changes.outputs["miri-runner"] = "ubuntu-26.04";
  assert.equal(runInNewContext(runner, context), "ubuntu-26.04", "the fallback output");
  context.needs.changes.outputs["miri-runner"] = "blacksmith-4vcpu-ubuntu-2404";
  context.github.run_attempt = 2;
  assert.equal(
    runInNewContext(runner, context),
    "ubuntu-26.04",
    "rerun-failed-jobs may reuse old selector output",
  );
  context.github.run_attempt = 1;
  context.needs.changes.outputs["miri-runner"] = undefined;
  assert.equal(runInNewContext(runner, context), "ubuntu-26.04", "missing output falls back");
  context.needs.changes.outputs["miri-runner"] = "unexpected-runner";
  assert.equal(runInNewContext(runner, context), "ubuntu-26.04", "unknown labels fail closed");
  context.cancelled = () => true;
  assert.equal(runInNewContext(condition, context), false);
  context.cancelled = () => false;
  context.github.event_name = "pull_request";
  context.needs.changes.outputs.miri = "false";
  assert.equal(
    runInNewContext(condition, context),
    false,
    "original Miri path filter remains effective",
  );
});

test("Miri allocation uses a trusted optional helper and routing edits trigger Miri", () => {
  const workflow = readWorkflow(".github/workflows/ci.yml");
  assert.doesNotMatch(workflow, /^  (?:miri|heavy)-runner:$/m, "selectors must not be jobs");
  const changes = indentedBlock(workflow, "changes", 2);
  assert.match(
    changes,
    /permissions:\n      actions: read\n      contents: read\n      pull-requests: read\n    outputs:/,
  );
  assert.doesNotMatch(changes, /secrets\.|id-token:|actions: write|contents: write/);
  const checkout = changesStep(workflow, "Check out the runner selectors from main");
  assert.match(checkout, /ref: refs\/heads\/main/);
  assert.match(checkout, /path: \.ci-selectors/);
  assert.match(checkout, /persist-credentials: false/);
  assert.match(checkout, /continue-on-error: true/);
  const selector = changesStep(workflow, "Select Miri runner");
  assert.match(selector, /id: miri-runner/);
  assert.match(selector, /github\.repository == 'fallow-rs\/fallow'/);
  assert.match(
    selector,
    /github\.event\.pull_request\.head\.repo\.full_name == github\.repository/,
  );
  assert.match(
    selector,
    /BLACKSMITH_MIRI_ALLOCATION: \$\{\{ vars\.BLACKSMITH_MIRI_ALLOCATION \}\}/,
  );
  assert.match(selector, /continue-on-error: true/);
  assert.match(selector, /working-directory: \.ci-selectors/);
  assert.match(
    selector,
    /if \[ ! -f scripts\/select-miri-runner\.mjs \]; then[\s\S]*runner=ubuntu-26.04[\s\S]*else[\s\S]*node scripts\/select-miri-runner\.mjs/,
  );
  const miri = indentedBlock(workflow, "miri", 2);
  assert.doesNotMatch(miri, /continue-on-error/);
  const paths = listedPaths(indentedBlock(changes, "miri", 12));
  assert.ok(paths.includes("crates/io/**"));
  const rustPaths = listedPaths(indentedBlock(changes, "rust", 12));
  for (const path of [
    ".github/workflows/ci.yml",
    "scripts/select-miri-runner.mjs",
    "scripts/select-miri-runner.test.mjs",
    "scripts/workflow-policy.test.mjs",
  ]) {
    assert.ok(paths.includes(path), `Miri filter is missing ${path}`);
    assert.ok(rustPaths.includes(path), `Rust filter is missing ${path}`);
  }
});

test("an unset Miri allocation skips selector startup without skipping Miri", async () => {
  const { runInNewContext } = await import("node:vm");
  const workflow = readWorkflow(".github/workflows/ci.yml");
  const condition = stepCondition(changesStep(workflow, "Select Miri runner"));
  const checkoutCondition = stepCondition(
    changesStep(workflow, "Check out the runner selectors from main"),
  );
  assert.ok(condition, "selector must declare its eligibility condition");
  const context = {
    vars: { BLACKSMITH_MIRI_ALLOCATION: "", BLACKSMITH_HEAVY_ALLOCATION: "" },
    github: {
      repository: "fallow-rs/fallow",
      event_name: "push",
      ref: "refs/heads/main",
      run_attempt: 1,
      actor: "maintainer",
    },
    steps: { filter: { outputs: { miri: "true" } }, policy: { outputs: { "main-full": "true" } } },
    needs: { changes: { outputs: { miri: "true", "miri-runner": "ubuntu-26.04" } } },
    always: () => true,
    cancelled: () => false,
  };
  assert.equal(runInNewContext(condition, context), false, "default CI must not run a selector");
  assert.equal(runInNewContext(checkoutCondition, context), false, "nor check out main");
  context.vars.BLACKSMITH_MIRI_ALLOCATION = '{"month":"2026-09","firstRunNumber":100,"slots":2}';
  assert.equal(runInNewContext(condition, context), true, "an allocation must reach the selector");
  assert.equal(runInNewContext(checkoutCondition, context), true);
  const miri = indentedBlock(workflow, "miri", 2);
  assert.equal(runInNewContext(bracketKeys(miri.match(/^    if: (.+)$/m)[1]), context), true);
  assert.equal(
    runInNewContext(bracketKeys(miri.match(/^    runs-on: \$\{\{ (.+) \}\}$/m)[1]), context),
    "ubuntu-26.04",
  );
});

test("ordinary main prose skips heavy CI while detection failures reach the aggregate", () => {
  const workflow = readWorkflow(".github/workflows/ci.yml");
  const changes = indentedBlock(workflow, "changes", 2);
  assert.match(changes, /main-full: \$\{\{ steps\.policy\.outputs\.main-full \}\}/u);
  assert.match(changes, /fetch-depth:.*event_name.*push.*\x270\x27.*\x271\x27/u);
  assert.match(changes, /scripts\/ci-change-policy\.mjs/u);
  for (const name of [
    "check",
    "check-lint",
    "drift",
    "windows-rust",
    "windows-drift",
    "windows-type-aware",
    "miri",
    "vscode",
    "vscode-package-targets",
    "vscode-target-host",
  ]) {
    const job = indentedBlock(workflow, name, 2);
    assert.match(job, /needs\.changes\.outputs\.main-full != 'false'/u, name);
  }
  const aggregate = indentedBlock(workflow, "ci-ok", 2);
  assert.match(aggregate, /needs: \[changes,/u);
  assert.match(aggregate, /if: always\(\)/u);
  assert.match(aggregate, /all\(\. == "success" or \. == "skipped"\)/u);
  for (const name of ["typos", "js-lint"]) {
    assert.doesNotMatch(indentedBlock(workflow, name, 2), /main-full/u);
  }
});

test("coverage skips prose computation and publishes only successful fresh artifacts", () => {
  const workflow = readWorkflow(".github/workflows/coverage.yml");
  const changes = indentedBlock(workflow, "changes", 2);
  assert.match(changes, /fetch-depth: 0/u);
  assert.match(changes, /scripts\/ci-change-policy\.mjs/u);
  const coverage = indentedBlock(workflow, "coverage", 2);
  assert.match(coverage, /needs: changes/u);
  assert.match(coverage, /always\(\).*needs\.changes\.outputs\.main-full != 'false'/u);
  assert.match(indentedBlock(workflow, "publish", 2), /needs\.coverage\.result == 'success'/u);
});

// A job in this list compares the pull request with its base branch, so a push
// has nothing to compare. The release push skips it. Only this list exempts a
// job from the release check below.
const PULL_REQUEST_ONLY_JOBS = ["cache-replay"];

test("main scheduling conditions execute release checks and fail closed", async () => {
  const { runInNewContext } = await import("node:vm");
  const workflow = readWorkflow(".github/workflows/ci.yml");
  const context = {
    github: { event_name: "push", event: { head_commit: { message: "chore: release v1.2.3" } } },
    needs: { changes: { outputs: { "main-full": "true" } } },
    startsWith: (value, prefix) => value.startsWith(prefix),
    always: () => true,
    cancelled: () => false,
  };
  const aggregate = indentedBlock(workflow, "ci-ok", 2);
  for (const match of indentedBlock(workflow, "jobs", 0).matchAll(/^ {2}([\w-]+):\n/gmu)) {
    const name = match[1];
    if (["changes", "ci-ok"].includes(name)) continue;
    const job = indentedBlock(workflow, name, 2);
    assert.ok(aggregate.includes(name), `${name} failures must reach CI`);
    if (PULL_REQUEST_ONLY_JOBS.includes(name)) continue;
    const condition = job
      .match(/^    if: (.+)$/mu)?.[1]
      ?.replace(/^"|"$/gu, "")
      .replace(/\.([\w]+-[\w-]+)/gu, '["$1"]');
    if (!condition) continue;
    assert.equal(runInNewContext(condition, context), true, `${name} must run for release`);
    context.needs.changes.outputs["main-full"] = undefined;
    assert.equal(runInNewContext(condition, context), true, `${name} must run with missing policy`);
    context.needs.changes.outputs["main-full"] = "false";
    assert.equal(runInNewContext(condition, context), false, `${name} may skip proven prose`);
    context.needs.changes.outputs["main-full"] = "true";
  }
  const coverage = indentedBlock(readWorkflow(".github/workflows/coverage.yml"), "coverage", 2);
  const condition = coverage.match(/^    if: (.+)$/mu)[1].replace(/\.([\w]+-[\w-]+)/gu, '["$1"]');
  context.needs.changes.result = "failure";
  context.needs.changes.outputs["main-full"] = "false";
  assert.equal(
    runInNewContext(condition, context),
    true,
    "failed coverage detection runs full even with stale false output",
  );
});

test("pull-request-only CI jobs run on a filtered pull request and never on a push", async () => {
  const { runInNewContext } = await import("node:vm");
  const workflow = readWorkflow(".github/workflows/ci.yml");
  const aggregate = indentedBlock(workflow, "ci-ok", 2);
  const releasePush = {
    event_name: "push",
    event: { head_commit: { message: "chore: release v1.2.3" } },
  };
  const pullRequest = { event_name: "pull_request", event: {} };
  for (const name of PULL_REQUEST_ONLY_JOBS) {
    const raw = indentedBlock(workflow, name, 2).match(/^ {4}if: (.+)$/mu)?.[1];
    assert.ok(raw, `${name} needs a job-level if:`);
    assert.doesNotMatch(raw, /always\(\)/u, `${name} must not run with always()`);
    assert.match(aggregate, new RegExp(`needs: \\[[^\\n]*\\b${name}\\b`, "u"));
    const condition = raw.replace(/^"|"$/gu, "").replace(/\.([\w]+-[\w-]+)/gu, '["$1"]');
    const evaluate = (github, filter) =>
      runInNewContext(condition, {
        github,
        needs: { changes: { outputs: { [name]: filter, "main-full": "true" } } },
        startsWith: (value, prefix) => value.startsWith(prefix),
        always: () => true,
        cancelled: () => false,
      });
    for (const filter of ["true", "false", undefined]) {
      assert.equal(evaluate(releasePush, filter), false, `${name} must skip the release push`);
      assert.equal(
        evaluate({ event_name: "push", event: {} }, filter),
        false,
        `${name} must skip a push`,
      );
    }
    assert.equal(
      evaluate(pullRequest, "true"),
      true,
      `${name} must run on a filtered pull request`,
    );
    for (const filter of ["false", "", undefined]) {
      assert.equal(
        evaluate(pullRequest, filter),
        false,
        `${name} must skip an unfiltered pull request`,
      );
    }
  }
});

test("Miri caches restore on PRs but save only on main", async () => {
  const { runInNewContext } = await import("node:vm");
  const miri = indentedBlock(readWorkflow(".github/workflows/ci.yml"), "miri", 2);
  const cache = miri.slice(miri.indexOf("- uses: Swatinem/rust-cache@"));
  const save = cache.match(/^          save-if: \$\{\{ (.+) \}\}$/m)?.[1];
  assert.ok(save, "Miri cache needs an explicit save policy");
  for (const [ref, expected] of [
    ["refs/heads/main", true],
    ["refs/pull/42/merge", false],
    ["refs/heads/topic", false],
  ]) {
    assert.equal(runInNewContext(save, { github: { ref } }), expected);
  }
  assert.doesNotMatch(
    cache.split("- name: Build Miri test binaries")[0],
    /\n\s+if:/,
    "PRs still restore the cache",
  );
});

test("CodSpeed simulation keeps its compatible runner without downgrading walltime", () => {
  const simulationJobs = [];
  const supportedSimulationRunners = new Set(["ubuntu-24.04"]);

  for (const file of readdirSync(".github/workflows")) {
    if (!file.endsWith(".yml")) continue;
    const workflow = readWorkflow(join(".github/workflows", file));
    for (const match of indentedBlock(workflow, "jobs", 0).matchAll(/^ {2}([\w-]+):\n/gmu)) {
      const name = match[1];
      const job = indentedBlock(workflow, name, 2);
      if (!/uses: CodSpeedHQ\/action@/u.test(job) || !/mode: simulation/u.test(job)) continue;
      simulationJobs.push(`${file}/${name}`);
      const runner = job.match(/^    runs-on: (.+)$/mu)?.[1];
      assert.ok(
        supportedSimulationRunners.has(runner),
        `${file}/${name}: CodSpeed simulation needs its known-compatible runner, received ${runner}`,
      );
    }
  }

  assert.ok(simulationJobs.includes("bench.yml/benchmark"));
  assert.ok(simulationJobs.includes("bench.yml/benchmark-crates"));
  assert.ok(simulationJobs.includes("bench.yml/benchmark-full"));
  assert.ok(simulationJobs.includes("bench.yml/cli-instructions"));
  const benchmark = readWorkflow(".github/workflows/bench.yml");
  for (const name of ["benchmark-harness", "determine-matrix"]) {
    assert.match(indentedBlock(benchmark, name, 2), /runs-on: ubuntu-26\.04/u);
  }
  for (const name of ["walltime-cli", "type-aware"]) {
    const job = indentedBlock(benchmark, name, 2);
    assert.match(job, /mode: walltime/u);
    assert.match(job, /^    runs-on: codspeed-macro-arm64-graviton-ubuntu-22-04$/mu);
  }
});

test("only bench.yml uploads to CodSpeed", () => {
  // CodSpeed takes the results for one commit from one workflow run. A second
  // workflow on the same commit gets "Benchmarks ran in several CI workflows".
  const uploaders = readdirSync(".github/workflows")
    .filter((file) => file.endsWith(".yml"))
    .filter((file) => /uses: CodSpeedHQ\/action@/u.test(readWorkflow(`.github/workflows/${file}`)));
  assert.deepEqual(uploaders, ["bench.yml"]);
});

test("bench.yml measures main nightly and a push only for the release commit", async () => {
  const { runInNewContext } = await import("node:vm");
  const benchmark = readWorkflow(".github/workflows/bench.yml");
  const triggers = [...indentedBlock(benchmark, "on", 0).matchAll(/^ {2}(\w+):/gmu)].map(
    (match) => match[1],
  );
  assert.deepEqual(triggers, ["pull_request", "push", "schedule", "workflow_dispatch"]);

  // Evaluate a GitHub expression of bench.yml for one event. A job condition
  // without a label of its own reads `github.event.label` as an empty object.
  const evaluate = (
    source,
    event_name,
    { labels = [], walltime = false, fork = false, message = "", ...event } = {},
  ) =>
    runInNewContext(
      source
        .replace(/\s+/gu, " ")
        .trim()
        .replaceAll("github.event.pull_request.labels.*.name", "__labels")
        .replaceAll("startsWith(", "__startsWith(")
        .replaceAll("contains(", "__contains("),
      {
        __labels: labels,
        __startsWith: (value, prefix) => String(value ?? "").startsWith(prefix),
        __contains: (list, value) => list.includes(value),
        github: {
          event_name,
          ref: "refs/pull/1/merge",
          repository: "fallow-rs/fallow",
          run_id: 42,
          event: {
            head_commit: { message },
            label: {},
            pull_request: {
              head: { repo: { full_name: fork ? "contributor/fallow" : "fallow-rs/fallow" } },
            },
            ...event,
          },
        },
        inputs: { walltime },
      },
    );
  const jobIf = (name) => {
    const job = indentedBlock(benchmark, name, 2);
    const condition =
      job.match(/^    if: >-\n((?: {6}.+\n)+)/mu)?.[1] ?? job.match(/^    if: (.+)$/mu)?.[1];
    assert.ok(condition, `${name} has an if`);
    return condition;
  };
  const labeled = (name, options = {}) => ({ action: "labeled", label: { name }, ...options });
  const release = { message: "chore: release v3.49.0" };

  const runs = (...args) => evaluate(jobIf("benchmark-harness"), ...args);
  assert.equal(runs("schedule"), true);
  assert.equal(runs("workflow_dispatch"), true);
  assert.equal(runs("push", release), true);
  assert.equal(runs("push", { message: "fix: something" }), false);
  assert.equal(runs("pull_request", { action: "synchronize" }), false);
  assert.equal(runs("pull_request", { action: "synchronize", labels: ["ci:perf"] }), true);
  // A label event for another label must not start a second ci:perf run.
  assert.equal(runs("pull_request", labeled("other", { labels: ["ci:perf"] })), false);
  assert.equal(runs("pull_request", labeled("ci:perf", { labels: ["ci:perf"] })), true);
  // The "ci:walltime" label starts one run, with or without "ci:perf", but
  // not for a fork and not again on a later push.
  for (const labels of [["ci:walltime"], ["ci:perf", "ci:walltime"]]) {
    assert.equal(runs("pull_request", labeled("ci:walltime", { labels })), true, String(labels));
  }
  assert.equal(
    runs("pull_request", labeled("ci:walltime", { labels: ["ci:walltime"], fork: true })),
    false,
  );
  assert.equal(runs("pull_request", { action: "synchronize", labels: ["ci:walltime"] }), false);

  // The run of the "ci:walltime" label skips the simulation jobs. The fast
  // shards need determine-matrix. The release push must not wait on a release
  // build of the CLI corpus.
  assert.match(indentedBlock(benchmark, "benchmark", 2), /^      - determine-matrix$/mu);
  const simulation = {
    "determine-matrix": { release: true, perf: true, walltime: false },
    "cli-instructions": { release: false, perf: true, walltime: false },
    "benchmark-full": { release: true, perf: false, walltime: false },
  };
  for (const [name, expected] of Object.entries(simulation)) {
    const condition = jobIf(name);
    assert.equal(evaluate(condition, "schedule"), true, `${name} nightly`);
    assert.equal(evaluate(condition, "push", release), expected.release, `${name} release`);
    assert.equal(
      evaluate(condition, "pull_request", labeled("ci:perf", { labels: ["ci:perf"] })),
      expected.perf,
      `${name} ci:perf`,
    );
    assert.equal(
      evaluate(condition, "pull_request", labeled("ci:walltime", { labels: ["ci:perf"] })),
      expected.walltime,
      `${name} ci:walltime`,
    );
  }
  for (const trigger of ["pull_request", "push"]) {
    assert.match(
      indentedBlock(indentedBlock(benchmark, "on", 0), trigger, 2),
      /- 'benchmarks\/cli-instructions\.sh'/u,
      trigger,
    );
  }
  // The label must start a run for a change of the type-aware companion alone.
  assert.match(
    indentedBlock(indentedBlock(benchmark, "on", 0), "pull_request", 2),
    /- 'tools\/type-aware-sidecar\/\*\*'/u,
  );

  // A ci:walltime run gets a group of its own: it does not cancel a ci:perf
  // run, and a later push does not cancel it.
  const group = indentedBlock(benchmark, "concurrency", 0).match(
    /^ {2}group: "bench-\$\{\{ (.+) \}\}"$/mu,
  )?.[1];
  assert.ok(group, "bench.yml has a concurrency group");
  const refGroup = "refs/pull/1/merge";
  assert.equal(evaluate(group, "pull_request", { action: "synchronize" }), refGroup);
  assert.equal(evaluate(group, "pull_request", labeled("ci:perf")), refGroup);
  assert.equal(evaluate(group, "pull_request", labeled("ci:walltime")), 42);
  assert.equal(evaluate(group, "push", release), 42);

  // The walltime jobs run at night, on the release commit, on a dispatch with
  // the walltime input and on the "labeled" event of "ci:walltime" for a
  // branch of this repository. A plain dispatch, such as the one of
  // scripts/verify-release-ci.mjs --dispatch-missing, must not wait on a macro
  // runner. A push to a pull request must not run them again. The release
  // build runs on a free GitHub runner with the Ubuntu release of the macro
  // runner image.
  for (const name of ["walltime-build-cli", "type-aware"]) {
    const runsWalltime = (...args) => evaluate(jobIf(name), ...args);
    assert.equal(runsWalltime("schedule"), true, `${name} nightly`);
    assert.equal(runsWalltime("workflow_dispatch", { walltime: true }), true, `${name} input`);
    assert.equal(runsWalltime("workflow_dispatch"), false, `${name} plain dispatch`);
    assert.equal(runsWalltime("push", release), true, `${name} release`);
    assert.equal(runsWalltime("push", { message: "fix: something" }), false, name);
    assert.equal(runsWalltime("pull_request", labeled("ci:walltime")), true, `${name} label`);
    assert.equal(
      runsWalltime("pull_request", labeled("ci:walltime", { fork: true })),
      false,
      `${name} fork`,
    );
    assert.equal(runsWalltime("pull_request", labeled("ci:perf")), false, `${name} ci:perf`);
    assert.equal(
      runsWalltime("pull_request", { action: "synchronize", labels: ["ci:walltime"] }),
      false,
      `${name} push to a labeled pull request`,
    );
  }
  assert.match(
    indentedBlock(benchmark, "walltime-build-cli", 2),
    /^    runs-on: ubuntu-22\.04-arm$/mu,
  );
  assert.match(indentedBlock(benchmark, "walltime-cli", 2), /^    needs: walltime-build-cli$/mu);
});

test("bench.yml compiles the shared benchmark dependencies once, with one Cargo job", () => {
  const { jobs } = readParsedWorkflow(".github/workflows/bench.yml");
  const dependencies = jobs["benchmark-dependencies"];
  const shard = jobs.benchmark;
  const step = (job, name) => {
    const found = job.steps.find((candidate) => candidate.name === name);
    assert.ok(found, name);
    return found;
  };

  // Cargo reuses the output only for the same image, flags and source times.
  assert.equal(dependencies["runs-on"], shard["runs-on"]);
  const times = "Set a fixed time on the sources";
  assert.equal(step(dependencies, times).run, step(shard, times).run);
  const tool = "Install cargo-codspeed";
  assert.equal(step(dependencies, tool).with.tool, step(shard, tool).with.tool);
  const command =
    "cargo codspeed build -p fallow-benchmarks --bench dependencies --features codspeed";
  const build = step(dependencies, "Build the shared dependencies");
  const unpack = step(shard, "Unpack the shared dependencies");
  for (const { run, env } of [build, unpack]) {
    assert.ok(run.includes(command));
    // Two concurrent compilers of the large crates exhaust the runner memory.
    assert.equal(env.CARGO_BUILD_JOBS, "1");
  }
  assert.equal(step(shard, "Build benchmark shard").env.CARGO_BUILD_JOBS, "2");
  assert.deepEqual(shard.needs, ["determine-matrix", "benchmark-dependencies"]);

  // The core and engine shards compile the large crates themselves. They do
  // not wait for the shared job, and their sources keep the checkout time, so
  // Cargo never accepts an old output from a restored Rust cache.
  const crates = jobs["benchmark-crates"];
  assert.equal(crates.needs, "determine-matrix");
  assert.equal(crates["timeout-minutes"], 60);
  assert.equal(step(crates, "Build benchmark shard").env.CARGO_BUILD_JOBS, "1");
  assert.ok(!crates.steps.some(({ name }) => name === times));
  assert.deepEqual(
    crates.steps.find(({ name }) => name === "Run benchmark shard"),
    shard.steps.find(({ name }) => name === "Run benchmark shard"),
  );

  // Full simulation compiles the same large crates with full debug info, so it
  // uses one Cargo job and the same 60-minute limit to avoid swap thrashing.
  const full = jobs["benchmark-full"];
  assert.equal(full["timeout-minutes"], 60);
  assert.equal(step(full, "Build full benchmark shard").env.CARGO_BUILD_JOBS, "1");

  // Each selected shard belongs to one of the two matrices. A job with an
  // empty matrix fails the run, so its condition must skip it.
  const split = step(jobs["determine-matrix"], "Determine affected benchmark shards").run;
  assert.match(
    split,
    /"fast_matrix=\$\(jq -c 'map\(select\(\.package == "fallow-benchmarks"\)\)'/u,
  );
  assert.match(
    split,
    /"crates_matrix=\$\(jq -c 'map\(select\(\.package != "fallow-benchmarks"\)\)'/u,
  );
  const output = (name) => `needs.determine-matrix.outputs.${name}`;
  assert.equal(dependencies.needs, "determine-matrix");
  assert.equal(dependencies.if, `${output("fast_matrix")} != '[]'`);
  assert.equal(crates.if, `${output("crates_matrix")} != '[]'`);
  assert.equal(shard.strategy.matrix.include, `\${{ fromJSON(${output("fast_matrix")}) }}`);
  assert.equal(crates.strategy.matrix.include, `\${{ fromJSON(${output("crates_matrix")}) }}`);
  for (const name of ["fast_matrix", "crates_matrix"]) {
    assert.equal(jobs["determine-matrix"].outputs[name], `\${{ steps.matrix.outputs.${name} }}`);
  }
  assert.match(unpack.run, /^rm -rf target\ntar /u);
});

test("failed selector steps discard partial Blacksmith output despite continue-on-error", async () => {
  const { runInNewContext } = await import("node:vm");
  const changes = indentedBlock(readWorkflow(".github/workflows/ci.yml"), "changes", 2);
  for (const id of ["miri-runner", "heavy-runner"]) {
    const output = changes.match(new RegExp(`^      ${id}: \\$\\{\\{ (.+) \\}\\}$`, "m"))?.[1];
    assert.ok(output, `Detect changes must publish ${id}`);
    const evaluate = (outcome) =>
      runInNewContext(bracketKeys(output), {
        steps: { [id]: { outcome, outputs: { runner: "blacksmith-4vcpu-ubuntu-2404" } } },
      });
    for (const outcome of ["failure", "skipped", "cancelled"]) {
      assert.equal(evaluate(outcome), "ubuntu-26.04", `${id} ${outcome}`);
    }
    assert.equal(evaluate("success"), "blacksmith-4vcpu-ubuntu-2404");
  }
});

test("workflow environments do not assign an explicit empty Cargo build target", () => {
  const checkTarget = (workflow, path) =>
    assert.doesNotMatch(
      workflow,
      /^[ \t]+CARGO_BUILD_TARGET:[ \t]*(?:''|"")?[ \t]*(?:#.*)?$/m,
      `${path} must omit CARGO_BUILD_TARGET instead of assigning an empty value`,
    );
  const directory = ".github/workflows";
  for (const file of readdirSync(directory).filter((name) => /\.ya?ml$/.test(name))) {
    const path = join(directory, file);
    const workflow = readWorkflow(path);
    checkTarget(workflow, path);
    if (file === "ci.yml") {
      for (const empty of ["", "''", '""']) {
        const invalid = workflow.replace(
          "  check:\n",
          `  check:\n    env:\n      CARGO_BUILD_TARGET: ${empty}\n`,
        );
        assert.throws(() => checkTarget(invalid, path), /must omit CARGO_BUILD_TARGET/);
      }
    }
  }
});

test("heavy jobs admit a reserved runner and retain GitHub fallback after selector failure", async () => {
  const { runInNewContext } = await import("node:vm");
  for (const [file, jobName] of [
    ["ci.yml", "check"],
    ["ci.yml", "check-lint"],
  ]) {
    const workflow = readWorkflow(`.github/workflows/${file}`);
    const job = indentedBlock(workflow, jobName, 2);
    const runner = bracketKeys(
      job.match(/^    runs-on: (.+)$/m)[1].replace(/^\$\{\{ | \}\}$/g, ""),
    );
    const blacksmith = "blacksmith-4vcpu-ubuntu-2404";
    const context = {
      github: { run_attempt: 1, event_name: "push" },
      matrix: { partition: 1 },
      needs: {
        changes: {
          outputs: { rust: "true", "main-full": "true", "heavy-runner": blacksmith },
        },
      },
      always: () => true,
      cancelled: () => false,
    };
    const setSelection = (runnerLabel) => {
      context.needs.changes.outputs["heavy-runner"] = runnerLabel;
    };
    const evaluateRunner = () =>
      runner === "ubuntu-26.04" ? runner : runInNewContext(runner, context);
    assert.equal(evaluateRunner(), blacksmith, `${file} must admit a reserved first attempt`);
    const condition = bracketKeys(job.match(/^    if: (.+)$/m)?.[1] ?? "");
    assert.ok(condition, `${file} must survive optional selector failure`);
    assert.match(job, /^    needs: changes$/m, `${jobName} must not wait for a selector job`);
    setSelection("ubuntu-26.04");
    assert.equal(runInNewContext(condition, context), true);
    assert.equal(evaluateRunner(), "ubuntu-26.04", "the selector fallback output");
    setSelection(blacksmith);
    if (jobName === "check") {
      context.matrix.partition = 2;
      assert.equal(evaluateRunner(), "ubuntu-26.04", "the credit model reserves one Check job");
      context.matrix.partition = 1;
    }
    context.github.run_attempt = 2;
    assert.equal(evaluateRunner(), "ubuntu-26.04", "retained outputs cannot admit reruns");
    context.github.run_attempt = 1;
    for (const label of [undefined, "blacksmith-8vcpu-ubuntu-2404"]) {
      setSelection(label);
      assert.equal(evaluateRunner(), "ubuntu-26.04");
    }
    context.cancelled = () => true;
    assert.equal(runInNewContext(condition, context), false);
    context.cancelled = () => false;
    context.github.event_name = "pull_request";
    context.needs.changes.outputs.rust = "false";
    assert.equal(runInNewContext(condition, context), false, "Check retains its path condition");
  }
});

const heavySelectorContext = (eventName) => ({
  vars: { BLACKSMITH_HEAVY_ALLOCATION: "", BLACKSMITH_MIRI_ALLOCATION: "" },
  github: {
    repository: "fallow-rs/fallow",
    run_attempt: 1,
    actor: "maintainer",
    ref: "refs/heads/main",
    event_name: eventName,
    event: { inputs: {}, pull_request: { head: { repo: { full_name: "fallow-rs/fallow" } } } },
  },
  steps: { filter: { outputs: { rust: "true" } }, policy: { outputs: { "main-full": "true" } } },
  needs: { changes: { outputs: { rust: "true", "main-full": "true" } } },
});

// Shared eligibility: no variable, reruns, Dependabot and forks never select.
const assertHeavySelectorEligibility = (runInNewContext, condition, context) => {
  assert.ok(condition, "the selector must gate startup");
  assert.equal(runInNewContext(condition, context), false, "no variable means no selector startup");
  context.vars.BLACKSMITH_HEAVY_ALLOCATION = "configured";
  assert.equal(runInNewContext(condition, context), true);
  context.github.run_attempt = 2;
  assert.equal(runInNewContext(condition, context), false);
  context.github.run_attempt = 1;
  context.github.actor = "dependabot[bot]";
  assert.equal(runInNewContext(condition, context), false);
  context.github.actor = "maintainer";
  context.github.repository = "fork/fallow";
  assert.equal(runInNewContext(condition, context), false);
  context.github.repository = "fallow-rs/fallow";
};

const assertHeavySelectorScript = (runInNewContext, selector, output) => {
  assert.match(
    selector,
    /BLACKSMITH_MIRI_ALLOCATION: \$\{\{ vars\.BLACKSMITH_MIRI_ALLOCATION \}\}/,
  );
  assert.match(selector, /if \[ ! -f scripts\/select-heavy-runner\.mjs \]; then/);
  assert.doesNotMatch(selector, /secrets\.|id-token:|contents: write/);
  assert.ok(output);
  for (const outcome of ["success", "failure", "skipped", "cancelled"]) {
    const step = { outcome, outputs: { runner: "blacksmith-4vcpu-ubuntu-2404" } };
    assert.equal(
      runInNewContext(bracketKeys(output), { steps: { runner: step, "heavy-runner": step } }),
      outcome === "success" ? "blacksmith-4vcpu-ubuntu-2404" : "ubuntu-26.04",
    );
  }
};

test("the CI heavy selector step skips startup when unset and publishes only trusted output", async () => {
  const { runInNewContext } = await import("node:vm");
  const workflow = readWorkflow(".github/workflows/ci.yml");
  const selector = changesStep(workflow, "Select Check runner");
  const condition = stepCondition(selector);
  const context = heavySelectorContext("push");
  assertHeavySelectorEligibility(runInNewContext, condition, context);
  context.github.event_name = "pull_request";
  assert.equal(runInNewContext(condition, context), true);
  context.github.event.pull_request.head.repo.full_name = "fork/fallow";
  assert.equal(runInNewContext(condition, context), false);
  context.github.event_name = "push";
  context.steps.filter.outputs.rust = "false";
  context.steps.policy.outputs["main-full"] = "false";
  assert.equal(runInNewContext(condition, context), false);
  const checkout = changesStep(workflow, "Check out the runner selectors from main");
  assert.match(checkout, /ref: refs\/heads\/main\n          path: \.ci-selectors/);
  assert.match(checkout, /persist-credentials: false/);
  assert.match(selector, /working-directory: \.ci-selectors/);
  const output = indentedBlock(workflow, "changes", 2).match(
    /^      heavy-runner: \$\{\{ (.+) \}\}$/m,
  )?.[1];
  assertHeavySelectorScript(runInNewContext, selector, output);
});

test("a scheduled CLI size run fails above the budget, as a dispatch does", () => {
  const workflow = readWorkflow(".github/workflows/release-validation.yml");
  const job = indentedBlock(workflow, "binary-size", 2);
  assert.doesNotMatch(job, /continue-on-error/u);
  const script = stepScript(job, "Combine minimal and default CLI measurements");
  // The stub prints the arguments of the ledger script and sets its exit code.
  const run = (event, { ledger = "", exitCode = 0 } = {}) =>
    runProcess("bash", ["-e", "-c", `node() { echo "args: $*"; return ${exitCode}; }\n${script}`], {
      encoding: "utf8",
      env: { ...process.env, GITHUB_EVENT_NAME: event, LEDGER: ledger, RUNNER_TEMP: "/tmp" },
    });
  const check = "args: scripts/binary-size-ledger.mjs --from /tmp/parts --check\n";

  assert.equal(run("schedule").stdout, check);
  assert.equal(run("schedule").status, 0);
  const above = run("schedule", { exitCode: 1 });
  assert.equal(above.status, 1);
  assert.ok(above.stdout.startsWith(check));
  assert.match(above.stdout, /^::error file=benchmarks\/ledger\/binary-size\.json::/mu);
  assert.match(above.stdout, /gh workflow run release-validation\.yml --ref main -f ledger=true/u);
  // The refresh sets every budget, also one that the growth did not exceed.
  assert.match(above.stdout, /Review each budget change, then commit .* with a reason/u);
  // Exit code 2 is an invalid measurement. A new budget does not repair it.
  const invalid = run("schedule", { exitCode: 2 });
  assert.equal(invalid.status, 2);
  assert.equal(invalid.stdout, check);

  for (const exitCode of [0, 1, 2]) {
    const dispatch = run("workflow_dispatch", { exitCode });
    assert.equal(dispatch.status, exitCode);
    assert.equal(dispatch.stdout, check);
  }
  assert.equal(
    run("workflow_dispatch", { ledger: "true" }).stdout,
    "args: scripts/binary-size-ledger.mjs --from /tmp/parts --write --update-budgets\n",
  );
  for (const sizeJob of ["binary-size-build", "binary-size"]) {
    assert.doesNotMatch(indentedBlock(workflow, sizeJob, 2), /--report-only/u, sizeJob);
  }
});

test("CI aggregate ignores optional selector failure while real Check failure propagates", async () => {
  const { spawnSync } = await import("node:child_process");
  const workflow = readWorkflow(".github/workflows/ci.yml");
  const aggregate = indentedBlock(workflow, "ci-ok", 2);
  const names = aggregate.match(/^    needs: \[([^\]]+)\]/m)[1].split(/,\s*/);
  assert.ok(names.includes("check"));
  assert.ok(names.includes("check-lint"));
  assert.ok(names.includes("windows-drift"));
  assert.ok(
    !names.includes("heavy-runner"),
    "optional selector failures are carried by Check fallback",
  );
  const step = workflowSteps(aggregate).find((text) =>
    text.startsWith("name: All checks passed\n"),
  );
  assert.match(step, /^ {8}env:\n {10}RESULTS: \$\{\{ toJSON\(needs\.\*\.result\) \}\}$/mu);
  const script = stepScript(aggregate, "All checks passed");
  assert.doesNotMatch(script, /\$\{\{/u, "the script reads the results from the environment");
  const aggregateStatus = (results) =>
    spawnSync("bash", ["-c", script], {
      encoding: "utf8",
      env: { ...process.env, RESULTS: results },
    }).status;
  for (const results of ["", "[]", "null", "{", '[""]', '["success",""]', '["success skipped"]']) {
    assert.notEqual(aggregateStatus(results), 0, `results: ${results}`);
  }
  // A pull-request-only job is skipped on every push, so a skip must pass.
  for (const job of ["check", ...PULL_REQUEST_ONLY_JOBS]) {
    assert.ok(names.includes(job), `${job} must reach CI`);
    for (const [result, success] of [
      ["success", true],
      ["skipped", true],
      ["failure", false],
      ["cancelled", false],
    ]) {
      const outcomes = names.map((name) => (name === job ? result : "success"));
      const status = aggregateStatus(JSON.stringify(outcomes));
      assert.equal(status === 0, success, `${job} ${result}`);
    }
  }
  const rustPaths = listedPaths(indentedBlock(indentedBlock(workflow, "changes", 2), "rust", 12));
  for (const path of ["scripts/select-heavy-runner.mjs", "scripts/select-heavy-runner.test.mjs"])
    assert.ok(rustPaths.includes(path), `routing edits must exercise Check: ${path}`);
});

test("heavy admission reserves the actual job timeouts including overhead", async () => {
  const { selectHeavyRunner } = await import("./select-heavy-runner.mjs");
  const source = readWorkflow(".github/workflows/ci.yml");
  // A CI Check slot covers every job that runs on the runner it selects:
  // Check and Lint and contracts. Each job has its own runner start, checkout
  // and cache overhead.
  const credits = ["check", "check-lint"]
    .map((name) => Number(indentedBlock(source, name, 2).match(/^    timeout-minutes: (\d+)$/m)[1]))
    .reduce((sum, minutes) => sum + minutes * 2 + 30, 0);
  const selectWithBudget = (budgetCredits) =>
    selectHeavyRunner(
      {
        GITHUB_REPOSITORY: "fallow-rs/fallow",
        GITHUB_EVENT_NAME: "push",
        GITHUB_REF: "refs/heads/main",
        GITHUB_WORKFLOW_REF: "fallow-rs/fallow/.github/workflows/ci.yml@refs/heads/main",
        GITHUB_RUN_ATTEMPT: "1",
        GITHUB_RUN_NUMBER: "1",
        GITHUB_ACTOR: "maintainer",
        HEAVY_JOB: "check",
        BLACKSMITH_HEAVY_ALLOCATION: JSON.stringify({
          month: "2026-09",
          budgetCredits,
          priorReservedCredits: 0,
          allocations: [{ workflow: "ci.yml", job: "check", firstRunNumber: 1, slots: 1 }],
        }),
      },
      new Date("2026-09-15T00:00:00Z"),
    );
  assert.equal(selectWithBudget(credits), "blacksmith-4vcpu-ubuntu-2404");
  assert.equal(selectWithBudget(credits - 1), "ubuntu-26.04");
});

// Git 2.55 starts a detached `git repack -d` after `git commit` when two loose
// objects share `objects/17`. The repack removes empty object directories
// while the next `git add` of a test fixture writes into them, and the test
// fails with "unable to create temporary file". Fixture helpers set
// `GIT_CONFIG_GLOBAL` and `GIT_CONFIG_NOSYSTEM`, so only command-scope config
// from the environment reaches every one of them.
test("every workflow that runs tests turns off git automatic maintenance", () => {
  const parsed = listWorkflowFiles().map((name) => ({
    name,
    doc: readParsedWorkflow(join(".github/workflows", name)),
  }));
  const testWorkflows = parsed.filter(({ doc }) => workflowRunsTests(doc));
  assert.notEqual(testWorkflows.length, 0, "the test-command pattern must match a workflow");
  const violations = parsed.flatMap(({ name, doc }) => checkGitMaintenanceHardening(doc, name));
  assert.deepEqual(violations, []);
});

// A job-level or step-level `GIT_CONFIG_COUNT` replaces the top-level one, and
// the jobs below it then run without the maintenance setting.
test("the drift harness builds fallow-mcp, fallow-lsp and its test target in one invocation", () => {
  // `fallow-cli` turns on more dependency features than `fallow-mcp`. A
  // separate `cargo build -p fallow-mcp` resolves a smaller feature set, and
  // the test step then compiles a second copy of most of the tree. The test
  // step must name the same packages for the same reason.
  const single =
    "cargo build -p fallow-cli -p fallow-mcp -p fallow-lsp --bin fallow-mcp --bin fallow-lsp --test drift";
  let drift = 0;
  for (const name of listWorkflowFiles()) {
    const source = readWorkflow(join(".github/workflows", name));
    assert.doesNotMatch(
      source,
      /cargo build -p fallow-mcp\s*$/m,
      `${name} builds fallow-mcp alone`,
    );
    const runs =
      source.match(/cargo test -p fallow-cli -p fallow-mcp -p fallow-lsp --test drift/g)?.length ??
      0;
    assert.equal(
      source.match(/cargo test [^\n]*--test drift/g)?.length ?? 0,
      runs,
      `${name} must test the drift harness with the packages of its build`,
    );
    drift += runs;
    assert.equal(source.split(single).length - 1, runs, `${name} must build each drift run once`);
  }
  assert.ok(drift >= 3, "the drift, Windows drift and release drift jobs run the harness");
});

test("only the top-level env of a workflow sets GIT_CONFIG variables", () => {
  const violations = listWorkflowFiles().flatMap((name) =>
    checkGitMaintenanceHardening(readParsedWorkflow(join(".github/workflows", name)), name).filter(
      (message) => message.includes("below top-level env"),
    ),
  );
  assert.deepEqual(violations, []);
});

test("Miri runs the selected tests of each crate in parallel", () => {
  const miri = indentedBlock(readWorkflow(".github/workflows/ci.yml"), "miri", 2);
  assert.match(miri, /^    name: Miri$/m, "Miri is a required status check name");
  // `cargo miri nextest run` starts one Miri process for each test, and each
  // start costs seconds, so it is slower than one `cargo miri test` per crate.
  assert.doesNotMatch(miri, /^\s+cargo [^\n]*miri nextest/m);
  const toolchain = 'cargo +"$MIRI_TOOLCHAIN" miri test';
  for (const command of [
    `${toolchain} -p fallow-types --lib --tests -- --skip proptests`,
    `${toolchain} -p fallow-io --lib --tests`,
    `${toolchain} -p fallow-graph --lib --tests -- "\${graph_shard_1[@]}" --skip proptests`,
    `${toolchain} -p fallow-graph --lib --tests -- "\${graph_shard_2[@]}" --skip proptests`,
    `${toolchain} -p fallow-graph --lib --tests -- "\${graph_shard_3[@]}" --skip proptests`,
    `${toolchain} -p fallow-graph --lib --tests -- "\${graph_shard_4[@]}" --skip proptests`,
    `${toolchain} -p fallow-extract --lib --tests css:: -- --skip sfc_css::`,
    `${toolchain} -p fallow-extract --lib --tests css_classes::`,
    `${toolchain} -p fallow-extract --lib --tests css_metrics::`,
    `${toolchain} -p fallow-extract --lib --tests suppress::`,
    `${toolchain} -p fallow-extract --lib --tests visitor::helpers::`,
  ]) {
    assert.equal(miri.split(`${command} || status=1`).length, 2, `Miri must run ${command} once`);
  }
  for (const crate of ["fallow-types", "fallow-io", "fallow-graph", "fallow-extract"]) {
    assert.ok(miri.includes(`${toolchain} -p ${crate} --lib --tests --no-run`));
  }
  // Shard 4 skips every filter of shards 1 to 3, so each fallow-graph test
  // runs in exactly one shard and a new module cannot fall out of the run.
  assert.ok(
    miri.includes(
      'for filter in "${graph_shard_1[@]}" "${graph_shard_2[@]}" "${graph_shard_3[@]}"; do graph_shard_4+=(--skip "$filter"); done',
    ),
    "the last fallow-graph shard must skip exactly the filters of the other shards",
  );
  assert.match(miri, /^ {10}graph_shard_4=\(\)$/m);
  // A filter matches a substring, so a filter inside another filter runs the
  // same tests in multiple shards.
  const filters = ["graph_shard_1", "graph_shard_2", "graph_shard_3"].flatMap((name) =>
    miri.match(new RegExp(`^ {10}${name}=\\(([^)]+)\\)$`, "m"))[1].split(" "),
  );
  for (const filter of filters) {
    const others = filters.filter((other) => other !== filter && other.includes(filter));
    assert.deepEqual(others, [], `fallow-graph shard filter ${filter} overlaps ${others}`);
  }
  assert.ok(
    miri.includes(
      "crates=(fallow-types fallow-io fallow-graph-1 fallow-graph-2 fallow-graph-3 fallow-graph-4 fallow-extract)",
    ),
    "Miri must start every unit",
  );
  const extract = miri.slice(
    miri.indexOf("fallow-extract)"),
    miri.indexOf(";;", miri.indexOf("fallow-extract)")),
  );
  assert.match(extract, /export MIRIFLAGS=-Zmiri-tree-borrows/);
  assert.equal(miri.match(/MIRIFLAGS/g)?.length, 1, "only extract uses Tree Borrows");
  // Each crate runs in the background and streams its output live, so a run
  // that hits the job timeout still shows the hung test. The step fails when
  // one crate fails or does not write its exit status.
  assert.ok(
    miri.includes(
      '{ run_crate "$crate" 2>&1 && s=0 || s=$?; echo "$s" > "$logs/$crate.status"; } \\\n' +
        '              | tee "$logs/$crate.log" | sed -u "s/^/[$crate] /" &',
    ),
    "Miri must stream each crate live and record its exit status",
  );
  assert.ok(miri.includes('for pid in "${pids[@]}"; do wait "$pid" || true; done'));
  assert.ok(
    miri.includes(
      'if [ "$(cat "$logs/$crate.status" 2>/dev/null)" = 0 ]; then result=passed; else result=failed; failed=1; fi',
    ),
    "Miri must fail a crate that has no zero exit status",
  );
  assert.match(miri, /exit "\$failed"/);
});

test("the Check, Lint and contracts, and Windows jobs run each step exactly once", () => {
  const workflow = readWorkflow(".github/workflows/ci.yml");
  const jobs = {
    check: [
      "Build extensions for the MCP tests",
      "Run tests",
      "Upload test report",
      "Run coverage producer conformance",
    ],
    "check-minimal-cli": [
      "Check the minimal CLI, signed mutation extension and optional command errors",
    ],
    "check-features": [
      "Run runtime-coverage integration tests (feature-gated stub sidecar)",
      "Run schema drift gate (feature-gated schema-emit binary)",
    ],
    "check-lint": [
      "Install contract bundle dependencies",
      "Run staged subgenerator integration tests",
      "Run contract bundle drift gate",
      "Clippy",
      "Clippy (test-sidecar-key and schema-emit features)",
      "Format",
    ],
    napi: ["Install NAPI package dependencies", "Build NAPI package", "Run NAPI smoke test"],
    "windows-rust": ["Test Windows path and subprocess handling"],
    "windows-clippy": ["Clippy platform-specific paths"],
    "windows-drift": [
      "Build fallow-mcp and fallow-lsp for the drift harness",
      "Test drift harness on Windows",
    ],
  };
  const stepNames = (text) => [...text.matchAll(/^ {6}- name: (.+)$/gm)].map((match) => match[1]);
  const allSteps = Object.keys(jobs).flatMap((job) => stepNames(indentedBlock(workflow, job, 2)));
  for (const [job, steps] of Object.entries(jobs)) {
    const jobSteps = stepNames(indentedBlock(workflow, job, 2));
    for (const step of steps) {
      assert.ok(jobSteps.includes(step), `${job} must run "${step}"`);
      if (step === "Upload test report") continue;
      assert.equal(
        allSteps.filter((name) => name === step).length,
        1,
        `"${step}" must run in exactly one of these jobs`,
      );
    }
  }
  assert.equal(
    indentedBlock(workflow, "check", 2).match(/^    name: (.+)$/m)?.[1],
    "Check (${{ matrix.partition }}/4)",
  );
  assert.equal(
    indentedBlock(workflow, "windows-rust", 2).match(/^    name: (.+)$/m)?.[1],
    "Windows path and subprocess handling",
  );
  const check = indentedBlock(workflow, "check", 2);
  const checkMinimalCli = indentedBlock(workflow, "check-minimal-cli", 2);
  const checkFeatures = indentedBlock(workflow, "check-features", 2);
  const lint = indentedBlock(workflow, "check-lint", 2);
  assert.doesNotMatch(check, /cargo clippy|cargo fmt|napi build/);
  assert.doesNotMatch(lint, /cargo nextest run|cargo test /);
  const napi = indentedBlock(workflow, "napi", 2);
  assert.doesNotMatch(lint, /napi build/);
  assert.match(check, /--partition hash:\$\{\{ matrix\.partition \}\}\/4/);
  assert.match(
    check,
    /name: Run coverage producer conformance\n\s+if: matrix\.partition == 1\n/u,
    '"Run coverage producer conformance" must run in partition 1',
  );
  assert.match(check, /partition: \[1, 2, 3, 4\]/);
  for (const job of [check, checkMinimalCli, checkFeatures, lint, napi]) {
    assert.match(job, /^    needs: changes$/m);
    assert.equal(job.match(/^    if: (.+)$/m)?.[1], check.match(/^    if: (.+)$/m)?.[1]);
  }
  const lintRunner = lint.match(/^    runs-on: \$\{\{ (.+) \}\}$/m)?.[1];
  assert.equal(
    check.match(/^    runs-on: (.+)$/m)?.[1],
    `\${{ matrix.partition == 1 && ${lintRunner} }}`,
    "only Check partition 1 shares the Lint and contracts runner",
  );
  assert.match(
    napi,
    /^    runs-on: ubuntu-26\.04$/m,
    "NAPI is outside the Blacksmith credit model",
  );
  assert.match(
    checkMinimalCli,
    /^    runs-on: ubuntu-26\.04$/m,
    "Minimal CLI check is outside the Blacksmith credit model",
  );
  assert.match(
    checkFeatures,
    /^    runs-on: ubuntu-26\.04$/m,
    "Feature-gated checks are outside the Blacksmith credit model",
  );
});

test("release build dependencies never receive the binary signing credential", () => {
  const workflow = readWorkflow(".github/workflows/release.yml");
  const build = indentedBlock(workflow, "build", 2);
  assert.doesNotMatch(
    build,
    /secrets\.|environment: release/u,
    "dependency execution must run outside the signing environment",
  );
  const signing = indentedBlock(workflow, "sign", 2);
  assert.match(signing, /needs: \[build, authenticode, release-ci, release-approval\]/u);
  assert.match(signing, /environment: release/u);
  assert.doesNotMatch(
    signing,
    /npm (?:ci|install)|pnpm install|cargo |pip install|cache@/u,
    "signing runner must not build or install repository dependencies",
  );
  assert.match(build, /name: unsigned-binaries-\$\{\{ matrix\.npm_dir \}\}/u);
  assert.doesNotMatch(build, /name: npm-\$\{\{|name: fallow-cli-\$\{\{/u);
  const buildPlatforms = Array.from(build.matchAll(/^\s+npm_dir: (\S+)$/gmu), (match) => match[1]);
  const signingPlatforms = Array.from(
    signing.matchAll(/^\s+- npm_dir: (\S+)$/gmu),
    (match) => match[1],
  );
  assert.deepEqual(
    signingPlatforms.toSorted(),
    buildPlatforms.toSorted(),
    "every built platform must be signed exactly once",
  );
  assert.match(
    indentedBlock(workflow, "npm-prep", 2),
    /needs: \[build, build-napi, sign\]/u,
    "npm-prep must wait for signed artifacts and NAPI addons",
  );
  assert.match(
    indentedBlock(workflow, "similar-code-conformance", 2),
    /needs: \[build, sign\]/u,
    "similar-code-conformance must wait for signed artifacts",
  );
});

test("Windows binaries get an Authenticode signature before packaging", () => {
  const workflow = readWorkflow(".github/workflows/release.yml");
  const build = indentedBlock(workflow, "build", 2);
  const authenticode = indentedBlock(workflow, "authenticode", 2);
  assert.match(authenticode, /needs: \[build, build-napi, release-ci, release-approval\]/u);
  assert.match(authenticode, /^ {4}environment: windows-signing$/mu);
  assert.equal(
    workflow.match(/environment: windows-signing/gu)?.length,
    1,
    "only the Authenticode job may request the signing identity",
  );
  assert.match(authenticode, /permissions:\n\s+contents: read\n\s+id-token: write\n/u);
  assert.doesNotMatch(
    authenticode,
    /secrets\.|actions\/checkout|npm (?:ci|install)|cargo |cache@/u,
    "the Authenticode runner must not read secrets or run repository code",
  );
  assert.match(authenticode, /uses: Azure\/artifact-signing-action@[0-9a-f]{40} #/u);
  assert.match(authenticode, /case "\$\{WINDOWS_SIGNING_MODE:-off\}" in/u);

  const windowsBuilds = Array.from(
    build.matchAll(/- target: (\S+-pc-windows-msvc)\n(?:\s+\w+: .+\n)*?\s+npm_dir: (\S+)/gu),
    (match) => `${match[2]} ${match[1]}`,
  );
  const signedBuilds = Array.from(
    authenticode.matchAll(/- npm_dir: (\S+)\n\s+target: (\S+)/gu),
    (match) => `${match[1]} ${match[2]}`,
  );
  assert.deepEqual(signedBuilds.toSorted(), windowsBuilds.toSorted());

  for (const name of [
    "fallow",
    "fallow-multicall",
    "fallow-lsp",
    "fallow-mcp",
    "fallow-similar-code",
  ]) {
    assert.match(
      authenticode,
      new RegExp(String.raw`\\payload\\${name}-\$\{\{ matrix\.npm_dir \}\}\.exe`, "u"),
    );
  }
  assert.match(authenticode, /\\napi\\fallow-node\.\$\{\{ matrix\.npm_dir \}\}\.node/u);
  for (const artifact of [
    "unsigned-binaries-${{ matrix.npm_dir }}",
    "napi-${{ matrix.npm_dir }}",
    "fallow-${{ matrix.target }}",
  ]) {
    assert.ok(
      authenticode.includes(`name: ${artifact}\n`),
      `${artifact} must be replaced by its signed copy`,
    );
  }
  assert.equal(authenticode.match(/overwrite: true/gu)?.length, 3);
});

test("npm publishing uses only environment-scoped trusted publishing", () => {
  const workflow = readWorkflow(".github/workflows/release.yml");
  const publisher = indentedBlock(workflow, "npm-publish", 2);
  assert.doesNotMatch(
    publisher,
    /secrets\.NPM_TOKEN/u,
    "a stolen bootstrap token must not bypass the trusted publisher policy",
  );
  assert.match(publisher, /NODE_AUTH_TOKEN: ''/u);
  assert.match(publisher, /id-token: write/u);
});

test("root npm installs disable lifecycle scripts by default", (t) => {
  assert.ok(existsSync(".npmrc"), "root npm installation must have a lifecycle script policy");
  const cwd = mkdtempSync(join(tmpdir(), "fallow-lifecycle-policy-"));
  t.after(() => rmSync(cwd, { recursive: true, force: true }));
  writeFileSync(
    join(cwd, "package.json"),
    JSON.stringify({
      name: "lifecycle-policy-fixture",
      version: "1.0.0",
      scripts: { preinstall: "node -e \"require('fs').writeFileSync('EXECUTED', 'yes')\"" },
    }),
  );
  const run = (args) => runProcess("npm", args, { cwd, encoding: "utf8" });
  const lock = run([
    "install",
    "--package-lock-only",
    "--ignore-scripts",
    "--no-audit",
    "--no-fund",
  ]);
  assert.equal(lock.status, 0, lock.stderr);
  const unsafe = run(["ci", "--ignore-scripts=false", "--no-audit", "--no-fund"]);
  assert.equal(unsafe.status, 0, unsafe.stderr);
  assert.equal(readFileSync(join(cwd, "EXECUTED"), "utf8"), "yes");
  rmSync(join(cwd, "EXECUTED"));
  copyFileSync(".npmrc", join(cwd, ".npmrc"));
  const safe = run(["ci", "--no-audit", "--no-fund"]);
  assert.equal(safe.status, 0, safe.stderr);
  assert.equal(
    existsSync(join(cwd, "EXECUTED")),
    false,
    "the root npm policy must stop lifecycle code from running during ordinary installs",
  );
});

test("ordinary workflow npm installs suppress dependency lifecycle scripts", () => {
  for (const path of ["bench.yml", "ci.yml"]) {
    const doc = readParsedWorkflow(`.github/workflows/${path}`);
    assert.deepEqual(checkPackageManagerHardening(doc, path, { checkNpm: true }), []);
  }
});

test("workflow pnpm installs are frozen and suppress dependency lifecycle scripts", () => {
  for (const path of ["ci.yml", "commitlint.yml", "contributors.yml"]) {
    const doc = readParsedWorkflow(`.github/workflows/${path}`);
    assert.deepEqual(checkPackageManagerHardening(doc, path, { checkPnpm: true }), []);
  }
});

test("the root manifest pins pnpm through engines only", () => {
  // pnpm/action-setup fails when its `version` input differs from the root
  // `packageManager`. The PGO and ecosystem jobs set up pnpm 12 for public
  // fixtures, so the root cannot use `packageManager`.
  // `devEngines.packageManager` is not safe either:
  // - npm fails `npm run` when no entry names npm.
  // - actions/setup-node turns on npm caching when an entry names npm. Each
  //   root `setup-node` step without `cache` then fails, because the root has
  //   no npm lockfile.
  // - Corepack ignores an array, so Dependabot selects pnpm 10 from the
  //   lockfile version. pnpm 10 removes the `packageManagerDependencies`
  //   document, and the frozen pnpm 11 install in CI then fails.
  // Dependabot reads `engines.pnpm`, and npm and setup-node ignore it.
  const rootPackage = JSON.parse(readFileSync("package.json", "utf8"));
  assert.equal(rootPackage.packageManager, undefined);
  assert.equal(rootPackage.devEngines, undefined);
  // A caret range, so Dependabot selects pnpm 11 and a contributor with a
  // newer pnpm 11 can still install.
  assert.match(
    rootPackage.engines.pnpm,
    /^\^\d+\.\d+\.\d+$/u,
    "pin a caret range of one pnpm major",
  );
  const lockfile = readFileSync("pnpm-lock.yaml", "utf8");
  assert.doesNotMatch(lockfile, /^---$/mu, "the root lockfile has one YAML document");
  assert.doesNotMatch(lockfile, /packageManagerDependencies/u);
  assert.equal(existsSync("package-lock.json"), false, "the root tools install with pnpm");
  const settings = readFileSync("pnpm-workspace.yaml", "utf8");
  assert.match(settings, /^minimumReleaseAge: 10080$/mu);
  assert.match(settings, /^strictDepBuilds: true$/mu);
  assert.doesNotMatch(settings, /^packages:/mu, "editors/vscode stays a separate pnpm project");
});

test("VSIX publishers use reviewed frozen graphs from the validated source commit", () => {
  const workflow = readWorkflow(".github/workflows/release.yml");
  const extension = JSON.parse(readFileSync("editors/vscode/package.json", "utf8"));
  for (const [jobName, directory, cli, token] of [
    ["vscode-publish-marketplace", "marketplace", "@vscode/vsce", "VSCE_PAT"],
    ["vscode-publish-open-vsx", "open-vsx", "ovsx", "OVSX_PAT"],
  ]) {
    const job = indentedBlock(workflow, jobName, 2);
    assert.doesNotMatch(job, /npm install -g/u, "global installs resolve an unfrozen graph");
    const prefix = `.github/publishers/${directory}`;
    assert.ok(job.includes(`npm ci --prefix ${prefix} --ignore-scripts --no-audit --no-fund`));
    assert.ok(
      job.includes(
        `npx --no-install --prefix ${prefix} ${cli === "ovsx" ? "ovsx" : "vsce"} publish`,
      ),
    );
    assert.match(job, /ref: \$\{\{ github\.sha \}\}/u);
    assert.match(job, /persist-credentials: false/u);
    assert.ok(job.includes(`sparse-checkout: ${prefix}`));
    assert.match(job, /sparse-checkout-cone-mode: false/u);
    assert.doesNotMatch(job, /cache:|actions\/cache|npm install|pnpm|cargo /u);
    assert.match(job, /permissions:\n\s+contents: read/u);
    assert.equal(job.match(/secrets\./gu)?.length, 1);
    const authMode = cli === "ovsx" ? "OVSX_AUTH_MODE" : "VSCE_AUTH_MODE";
    assert.ok(job.includes(`${authMode}: \${{ vars.${authMode} || 'pat' }}`));
    const tokenCondition =
      cli === "ovsx"
        ? "vars.OVSX_AUTH_MODE != 'oidc'"
        : "(vars.VSCE_AUTH_MODE == '' || vars.VSCE_AUTH_MODE == 'pat')";
    assert.ok(job.includes(`${token}: \${{ ${tokenCondition} && secrets.${token} || '' }}`));
    assert.match(job, /id-token: write/u);

    const manifest = JSON.parse(readFileSync(`${prefix}/package.json`, "utf8"));
    const lock = JSON.parse(readFileSync(`${prefix}/package-lock.json`, "utf8"));
    assert.equal(manifest.private, true);
    assert.equal(manifest.dependencies[cli], extension.devDependencies[cli]);
    assert.deepEqual(Object.keys(manifest.dependencies), [cli]);
    assert.equal(lock.lockfileVersion, 3);
    assert.deepEqual(lock.packages[""].dependencies, manifest.dependencies);
    assert.equal(lock.packages[`node_modules/${cli}`].version, manifest.dependencies[cli]);
    if (cli === "ovsx") {
      assert.equal(manifest.overrides["@vscode/vsce"], extension.devDependencies["@vscode/vsce"]);
      assert.equal(
        lock.packages["node_modules/@vscode/vsce"].version,
        manifest.overrides["@vscode/vsce"],
      );
    }
    const dependencies = Object.entries(lock.packages).filter(([path]) => path !== "");
    assert.ok(dependencies.length > 0);
    for (const [path, dependency] of dependencies) {
      assert.match(path, /^node_modules\//u);
      assert.match(dependency.version, /^\d+\.\d+\.\d+(?:-[\w.-]+)?$/u, path);
      assert.match(dependency.resolved, /^https:\/\/registry\.npmjs\.org\//u, path);
      assert.match(dependency.integrity, /^sha512-[A-Za-z0-9+/]+={0,2}$/u, path);
      assert.equal(dependency.link, undefined, path);
    }
  }
});

test("Marketplace Entra login is conditional, subscription-free and follows frozen tool installation", () => {
  const workflow = readWorkflow(".github/workflows/release.yml");
  const job = indentedBlock(workflow, "vscode-publish-marketplace", 2);
  const install = job.indexOf("- name: Install VS Code Marketplace publisher");
  const config = job.indexOf("- name: Validate Marketplace Azure identity configuration");
  const login = job.indexOf("- name: Authenticate Marketplace with Microsoft Entra");
  const publish = job.indexOf("- name: Publish every target to VS Code Marketplace");
  assert.ok(install >= 0 && install < config && config < login && login < publish);
  const configStep = job.slice(config, login);
  const loginStep = job.slice(login, publish);
  for (const step of [configStep, loginStep]) {
    assert.match(step, /if: vars\.VSCE_AUTH_MODE == 'azure'/u);
    assert.doesNotMatch(step, /secrets\./u);
  }
  assert.match(loginStep, /uses: azure\/login@[0-9a-f]{40}/u);
  assert.match(loginStep, /client-id: \$\{\{ vars\.VSCE_AZURE_CLIENT_ID \}\}/u);
  assert.match(loginStep, /tenant-id: \$\{\{ vars\.VSCE_AZURE_TENANT_ID \}\}/u);
  assert.match(loginStep, /allow-no-subscriptions: true/u);
  assert.match(loginStep, /audience: api:\/\/AzureADTokenExchange/u);
  assert.doesNotMatch(loginStep, /subscription-id:|creds:|continue-on-error:/u);
  assert.match(
    job.slice(publish),
    /MARKETPLACE_AZURE_AUTHENTICATED: \$\{\{ steps\.marketplace_azure_login\.outcome == 'success' \}\}/u,
  );
  assert.match(job, /environment: release/u);
  assert.match(job, /id-token: write/u);
});

test("Marketplace identity verification is a protected manual read with no publication credentials", () => {
  const workflow = readWorkflow(".github/workflows/verify-marketplace-identity.yml");
  const job = indentedBlock(workflow, "profile", 2);
  assert.match(workflow, /on:\n\s+workflow_dispatch:/u);
  assert.doesNotMatch(
    workflow,
    /^\s+(?:push|pull_request|pull_request_target|schedule|workflow_call):/mu,
  );
  assert.match(
    job,
    /if: github\.event_name == 'workflow_dispatch' && github\.ref == 'refs\/heads\/main'/u,
  );
  assert.match(job, /environment: release/u);
  assert.match(job, /permissions:\n\s+contents: read\n\s+id-token: write/u);
  assert.match(job, /ref: \$\{\{ github\.sha \}\}/u);
  assert.match(job, /persist-credentials: false/u);
  assert.match(job, /sparse-checkout: \|\n\s+\.github\/scripts\/marketplace-profile\.mjs/u);
  assert.match(job, /sparse-checkout-cone-mode: false/u);
  assert.match(job, /package-manager-cache: false/u);
  assert.match(job, /uses: azure\/login@[0-9a-f]{40}/u);
  assert.match(job, /client-id: \$\{\{ vars\.VSCE_AZURE_CLIENT_ID \}\}/u);
  assert.match(job, /tenant-id: \$\{\{ vars\.VSCE_AZURE_TENANT_ID \}\}/u);
  assert.match(job, /allow-no-subscriptions: true/u);
  assert.match(job, /audience: api:\/\/AzureADTokenExchange/u);
  assert.doesNotMatch(
    job,
    /secrets\.|VSCE_PAT|SIGNING|subscription-id:|creds:|continue-on-error:|npx|\bpublish\b|upload-artifact|contents: write/u,
  );
  const config = job.indexOf("--validate-config");
  const login = job.indexOf("uses: azure/login@");
  const profile = job.indexOf("- name: Read validated Marketplace profile ID");
  assert.ok(config >= 0 && config < login && login < profile);
});

test("release preflight checks secrets for the active publisher modes", () => {
  const procedure = readFileSync("docs/development/release-procedure.md", "utf8");
  const block = procedure.match(/```bash\n(   set -euo pipefail\n   custom=[\s\S]*?)   ```/u)?.[1];
  assert.ok(block, "release credential preflight shell block must exist");
  const run = (
    vsce,
    ovsx,
    repoSecrets,
    envSecrets,
    client = "18767c00-8be6-4496-8b73-e2cccd03a87a",
    windowsSigningMode = "authenticode",
    approvalReviewers = "1",
    approval = {},
  ) => {
    const shell = `gh() {
      case "$*" in
        *custom_branch_policies*) echo true ;;
        *required_reviewers*) echo "$TEST_APPROVAL_REVIEWERS" ;;
        *can_admins_bypass*) echo "$TEST_APPROVAL_BYPASS" ;;
        *release-approval/deployment-branch-policies*) echo "$TEST_APPROVAL_POLICY" ;;
        *deployment-branch-policies*) echo main ;;
        *"secret list"*"--env release-approval"*) printf '%s' "$TEST_APPROVAL_SECRETS" ;;
        *"variable list"*"--env release-approval"*) printf '%s' "$TEST_APPROVAL_SECRETS" ;;
        *"variable list"*"--env windows-signing"*) printf '%s' "$TEST_SIGNING_VARIABLES" ;;
        *"variable list"*) printf '%s' "$TEST_VARIABLES" ;;
        *"secret list"*"--env release"*) printf '%s' "$TEST_ENV_SECRETS" ;;
        *"secret list"*) printf '%s' "$TEST_REPO_SECRETS" ;;
        *) return 2 ;;
      esac
    }
${block}`;
    return runProcess("bash", ["-eu", "-c", shell], {
      encoding: "utf8",
      env: {
        ...process.env,
        TEST_VARIABLES: JSON.stringify([
          { name: "VSCE_AUTH_MODE", value: vsce },
          { name: "OVSX_AUTH_MODE", value: ovsx },
          { name: "VSCE_AZURE_CLIENT_ID", value: client },
          { name: "VSCE_AZURE_TENANT_ID", value: "3e942fa4-e6cf-44a2-b0ef-dc2b0c6c3761" },
        ]),
        TEST_SIGNING_VARIABLES: JSON.stringify([
          { name: "WINDOWS_SIGNING_MODE", value: windowsSigningMode },
        ]),
        TEST_APPROVAL_REVIEWERS: approvalReviewers,
        TEST_APPROVAL_BYPASS: approval.bypass ?? "false",
        TEST_APPROVAL_POLICY: approval.policy ?? "main:branch",
        TEST_APPROVAL_SECRETS: approval.secrets ?? "",
        TEST_REPO_SECRETS: repoSecrets.join("\n"),
        TEST_ENV_SECRETS: envSecrets.join("\n"),
      },
    });
  };
  const signingKeys = ["ED25519_BINARY_SIGNING_PRIVATE_KEY", "MLDSA65_BINARY_SIGNING_PRIVATE_KEY"];
  const azure = run("azure", "oidc", [], [...signingKeys]);
  assert.equal(azure.status, 0, azure.stderr);
  const client = "18767c00-8be6-4496-8b73-e2cccd03a87a";
  assert.equal(run("azure", "oidc", [], [...signingKeys], client, "off").status, 0);
  assert.notEqual(run("azure", "oidc", [], [...signingKeys], client, "invalid").status, 0);
  const unreviewed = run("azure", "oidc", [], [...signingKeys], client, "authenticode", "0");
  assert.notEqual(unreviewed.status, 0);
  assert.match(unreviewed.stderr, /release-approval environment has no required reviewer/u);
  for (const [approval, message] of [
    [{ bypass: "true" }, /lets administrators bypass/u],
    [{ policy: "main:tag" }, /release-approval environment admits/u],
    [{ secrets: "TOKEN" }, /holds a secret or variable/u],
  ]) {
    const drift = run("azure", "oidc", [], [...signingKeys], client, "authenticode", "1", approval);
    assert.notEqual(drift.status, 0, JSON.stringify(approval));
    assert.match(drift.stderr, message);
  }
  assert.equal(run("oidc", "oidc", [], [...signingKeys]).status, 0);
  assert.notEqual(run("azure", "oidc", [], [...signingKeys], "invalid").status, 0);
  assert.notEqual(run("invalid", "oidc", [], [...signingKeys]).status, 0);
  assert.notEqual(run("azure", "invalid", [], [...signingKeys]).status, 0);
  const missing = run("", "", [], [...signingKeys]);
  assert.notEqual(missing.status, 0);
  assert.match(missing.stderr, /VSCE_PAT is missing/u);
  assert.equal(run("pat", "pat", [], [...signingKeys, "VSCE_PAT", "OVSX_PAT"]).status, 0);
  const retained = run("azure", "oidc", ["VSCE_PAT", "OVSX_PAT"], [...signingKeys]);
  assert.equal(retained.status, 0, retained.stderr);
  assert.match(retained.stderr, /VSCE_PAT is a repository secret/u);
  assert.match(retained.stderr, /OVSX_PAT is a repository secret/u);
  const duplicate = run("azure", "oidc", ["VSCE_PAT"], [...signingKeys, "VSCE_PAT"]);
  assert.notEqual(duplicate.status, 0);
  assert.match(duplicate.stderr, /VSCE_PAT exists at both levels/u);
  assert.notEqual(run("azure", "oidc", [], []).status, 0);
  for (const key of signingKeys) {
    const absent = run(
      "azure",
      "oidc",
      [],
      signingKeys.filter((name) => name !== key),
    );
    assert.notEqual(absent.status, 0);
    assert.match(absent.stderr, new RegExp(`${key} is missing`, "u"));
  }
});

const NODE_SCRIPT_COMMAND = /\bnode\s+(?:\.\/)?([\w./-]+\.mjs)\b/gu;
// Each form gives the package directory in group 1 and the script name in
// group 2. A bare `pnpm <name>` can also be a pnpm command, so only the
// explicit forms must name a package script.
const PACKAGE_SCRIPT_FORMS = [
  { pattern: /\bnpm(?:\s+--prefix\s+([\w./-]+))?\s+run\s+([\w:-]+)/gu, explicit: true },
  { pattern: /\bnpm(?:\s+--prefix\s+([\w./-]+))?\s+(test)\b/gu, explicit: true },
  { pattern: /\bpnpm(?:\s+--dir\s+([\w./-]+))?\s+run\s+([\w:-]+)/gu, explicit: true },
  { pattern: /\bpnpm(?:\s+--dir\s+([\w./-]+))?\s+(?!run\b)([\w:-]+)/gu, explicit: false },
];
const PREFIX_OPTION = /\s--prefix\s+([\w./-]+)/u;
const CD_COMMAND = /(?:^|&&|;|\|\||\s)cd\s+([\w./-]+)\s*(?:&&|;|$)/u;
const NODE_START_CALL =
  /\b(?:spawnSync|execFileSync|spawn|execFile)\s*\(\s*process\.execPath\s*\s*,\s*\[([^\]]*)\]/gu;

const parsedWorkflowDocuments = () => {
  const workflowFiles = listWorkflowFiles().map((name) => join(".github/workflows", name));
  return [...workflowFiles, ...listCompositeActionFiles()].map(readParsedWorkflow);
};

const packageScripts = (packageDir) => {
  const manifest = join(packageDir, "package.json");
  return existsSync(manifest) ? (JSON.parse(readFileSync(manifest, "utf8")).scripts ?? {}) : {};
};

const packageCommands = (line, lineDir) =>
  PACKAGE_SCRIPT_FORMS.flatMap(({ pattern, explicit }) =>
    Array.from(line.matchAll(pattern), (match) => ({
      packageDir: match[1] ?? PREFIX_OPTION.exec(line.slice(match.index))?.[1] ?? lineDir,
      name: match[2],
      explicit,
    })),
  );

// A package script can run other package scripts, so follow each one once.
const followPackageScript = ({ packageDir, name, explicit }, state) => {
  const body = packageScripts(packageDir)[name];
  if (body === undefined) {
    if (explicit) state.unknown.push(`${packageDir}: ${name}`);
    return [];
  }
  const key = `${packageDir}:${name}`;
  if (state.seen.has(key)) return [];
  state.seen.add(key);
  return commandScripts(body.split("\n"), packageDir, state);
};

const lineScripts = (line, lineDir, state) => [
  ...Array.from(line.matchAll(NODE_SCRIPT_COMMAND), (match) => join(lineDir, match[1])),
  ...packageCommands(line, lineDir).flatMap((command) => followPackageScript(command, state)),
];

// A shell keeps the directory of a `cd`, so a `cd <dir>` moves every later
// command of the same step or package script.
const commandScripts = (lines, startDir, state) => {
  let dir = startDir;
  return lines.flatMap((line) => {
    const cd = CD_COMMAND.exec(line);
    if (cd) dir = join(dir, cd[1]);
    return lineScripts(line, dir, state);
  });
};

const workflowRunScripts = () => {
  const state = { seen: new Set(), unknown: [] };
  const scripts = parsedWorkflowDocuments().flatMap((doc) =>
    commandSteps(doc).flatMap((step) => commandScripts(step.lines, step.dir, state)),
  );
  // CI runs the runner selectors from a checkout of main in `.ci-selectors`,
  // which holds the same tracked scripts.
  for (const [index, script] of scripts.entries()) {
    scripts[index] = script.replace(/^\.ci-selectors\//u, "");
  }
  return {
    scripts: [...new Set(scripts)]
      .filter((script) => !script.endsWith(".test.mjs") && !script.includes("node_modules"))
      .toSorted(),
    unknown: [...new Set(state.unknown)].toSorted(),
  };
};

// A main guard decides at run time if the module was started or imported.
// When it decides wrong, the script does no work and exits with 0.
const hasMainGuard = (source) =>
  (source.includes("process.argv[1]") && source.includes("import.meta.url")) ||
  /\bisDirectInvocation\s*\(\s*import\.meta\.url\s*\)/u.test(source);

const escapeRegExp = (text) => text.replace(/[.*+?^${}()|[\]\\]/gu, "\\$&");

// A start test starts the script itself: the argument list of a
// `process.execPath` start call names the script, or names a constant whose
// value names it. A spawn of another file plus a mention elsewhere is no proof.
const hasStartTest = (script) => {
  const testPath = script.replace(/\.mjs$/u, ".test.mjs");
  if (!existsSync(testPath)) return false;
  const source = readFileSync(testPath, "utf8");
  const name = escapeRegExp(script.slice(script.lastIndexOf("/") + 1));
  const namesScript = (text) => new RegExp(`["'\`/]${name}["'\`]`, "u").test(text);
  const constantNamesScript = (identifier) =>
    new RegExp(`\\b(?:const|let)\\s+${identifier}\\s*=[^;]*["'\`/]${name}["'\`]`, "u").test(source);
  return Array.from(source.matchAll(NODE_START_CALL), (match) => match[1]).some(
    (args) =>
      namesScript(args) ||
      Array.from(args.matchAll(/(?<![\w$.])[A-Za-z_$][\w$]*/gu), (id) => id[0]).some(
        constantNamesScript,
      ),
  );
};

test("every guarded script that a workflow runs has a start test", () => {
  const { scripts, unknown } = workflowRunScripts();
  assert.deepEqual(unknown, [], "a workflow runs a package script that does not exist");
  assert.ok(scripts.length > 0, "found no workflow script commands");
  for (const script of scripts) {
    assert.ok(existsSync(script), `${script} is run by a workflow but does not exist`);
  }
  const missing = scripts.filter(
    (script) => hasMainGuard(readFileSync(script, "utf8")) && !hasStartTest(script),
  );
  assert.deepEqual(
    missing,
    [],
    "A workflow runs these scripts, and each has a main guard but no start test. " +
      "Add a sibling <name>.test.mjs that starts the script as a process and " +
      "checks that its work began, so a guard that never matches cannot pass CI.",
  );
});

// A file URL built from a string skips URL encoding, so the guard never
// matches a path with a space or a `%`, and the script does no work.
const STRING_FILE_URL_GUARD = /`file:\/\/\$\{process\.argv\[1\]\}`/u;

test("no main guard builds a file URL from a string", () => {
  const listed = runProcess("git", ["ls-files", "*.mjs"], { encoding: "utf8" });
  assert.equal(listed.status, 0, listed.stderr);
  const offenders = listed.stdout
    .split("\n")
    .filter((path) => path !== "" && existsSync(path))
    .filter((path) => STRING_FILE_URL_GUARD.test(readFileSync(path, "utf8")));
  assert.deepEqual(
    offenders,
    [],
    "Use `isDirectInvocation(import.meta.url)` or compare real paths inside try/catch in the main guard.",
  );
});

/** The only condition that a job of release.yml may have, by its channel. */
const releaseJobCondition = (name) => {
  if (name === "release-ready") return "${{ !cancelled() && !inputs.auth_check }}";
  const channel = CHANNEL_SKIPS.rc.includes(name)
    ? "stable"
    : CHANNEL_SKIPS.stable.includes(name)
      ? "rc"
      : null;
  return channel
    ? `\${{ !inputs.auth_check && needs.release-context.outputs.channel == '${channel}' }}`
    : "${{ !inputs.auth_check }}";
};

test("the release channel decides the npm dist-tag and the final gate", () => {
  const workflow = readWorkflow(".github/workflows/release.yml");
  const context = indentedBlock(workflow, "release-context", 2);
  const npmPublish = indentedBlock(workflow, "npm-publish", 2);
  const candidateTags = indentedBlock(workflow, "npm-candidate-tags", 2);
  const ready = indentedBlock(workflow, "release-ready", 2);

  // One place parses the tag. A copy of the format in a job can differ.
  assert.match(context, /channel: \$\{\{ steps\.channel\.outputs\.channel \}\}/u);
  assert.match(context, /npm_tag: \$\{\{ steps\.channel\.outputs\.npm_tag \}\}/u);
  for (const file of ["release.yml", "release-published.yml"]) {
    assert.doesNotMatch(
      readWorkflow(`.github/workflows/${file}`),
      /\[0-9\]\+\\\.\[0-9\]\+\\\./u,
      `${file} must read the channel from scripts/release-channel.mjs`,
    );
  }

  assert.match(npmPublish, /NPM_TAG: \$\{\{ needs\.release-context\.outputs\.npm_tag \}\}/u);
  assert.match(
    npmPublish,
    /stable:latest\) TAG_ARGS=\(\) ;;\n\s+rc:next\) TAG_ARGS=\(--tag next\) ;;/u,
  );
  for (const [line] of npmPublish.matchAll(/^.*\bnpm (?:stage )?publish "\$.*$/gmu)) {
    assert.match(line, /"\$\{TAG_ARGS\[@\]\}" 2>&1\)$/u, "each publish must pass the dist-tag");
  }
  const order = [
    "npm-release-tags.mjs check",
    "id: publish",
    "done < tarballs/manifest.tsv",
    "npm-release-tags.mjs verify",
    'npm stage publish "$DEFERRED_FILE"',
  ].map((text) => npmPublish.indexOf(text));
  assert.ok(
    order.every((position, index) => position !== -1 && position > (order[index - 1] ?? -1)),
    "check before the first publish, and verify `latest` before the root is staged",
  );

  assert.match(candidateTags, /needs: \[release-context, npm-publish, npm-root-approved\]/u);
  assert.match(candidateTags, /npm-release-tags\.mjs verify --tag "\$RELEASE_TAG"$/mu);
  assert.doesNotMatch(candidateTags, /--except|environment:|secrets\.|id-token/u);

  assert.match(ready, /RELEASE_NEEDS: \$\{\{ toJSON\(needs\) \}\}/u);
  assert.match(ready, /release-channel\.mjs gate --channel "\$RELEASE_CHANNEL"$/mu);
  assert.doesNotMatch(ready, /continue-on-error/u);
  const needs = jobNeeds(
    parsedWorkflowJobs(parseWorkflow(workflow, ".github/workflows/release.yml"))["release-ready"],
  );
  for (const job of Object.values(CHANNEL_SKIPS).flat()) {
    assert.ok(needs.includes(job), `release-ready must need ${job}`);
  }
});

test("release auth check cannot start any release build or publication job", () => {
  const workflow = readWorkflow(".github/workflows/release.yml");
  assert.match(
    workflow,
    /auth_check:\n\s+description:[^\n]*\n\s+required: false\n\s+default: false\n\s+type: boolean/u,
  );
  const context = indentedBlock(workflow, "release-context", 2);
  assert.match(context, /^    if: \$\{\{ !inputs.auth_check \}\}$/mu);
  const names = Array.from(
    indentedBlock(workflow, "jobs", 0).matchAll(/^ {2}([a-z][a-z0-9-]*):$/gmu),
    (match) => match[1],
  );
  const reachable = new Set(["release-context", "release-approval"]);
  for (let pass = 0; pass < names.length; pass++) {
    for (const name of names) {
      if (name === "publisher-auth-check" || name === "release-approval") continue;
      const job = indentedBlock(workflow, name, 2);
      assert.equal(job.match(/^ {4}if: (.*)$/mu)?.[1], releaseJobCondition(name), name);
      // release-ready runs after a skipped need and then requires the exact
      // result of each need. Every other job keeps the implicit success().
      if (name !== "release-ready") assert.doesNotMatch(job, /always\(\)|!cancelled\(\)/u);
      const needs =
        job
          .match(/^    needs: (.+)$/mu)?.[1]
          .replaceAll("[", "")
          .replaceAll("]", "")
          .split(/,\s*/u) ?? [];
      if (needs.length && needs.every((dependency) => reachable.has(dependency)))
        reachable.add(name);
    }
  }
  assert.deepEqual(
    [...reachable].toSorted(),
    names.filter((name) => name !== "publisher-auth-check").toSorted(),
  );
  const auth = indentedBlock(workflow, "publisher-auth-check", 2);
  assert.match(auth, /if: inputs.auth_check && github.ref == 'refs\/heads\/main'/u);
  assert.match(auth, /environment: release/u);
  assert.match(auth, /^ {4}needs: release-approval$/mu);
  assert.match(auth, /id-token: write/u);
  assert.doesNotMatch(
    auth,
    /secrets\.|npm|npx|cargo|upload-artifact|download-artifact|packagePath/u,
  );
  assert.match(auth, /node .github\/scripts\/publisher-auth-check.mjs/u);
});

test("auth-only npm exchanges use the exact release publication inventory", async () => {
  const { NPM_PACKAGES } = await import("../.github/scripts/publisher-auth-check.mjs");
  const workflow = readWorkflow(".github/workflows/release.yml");
  const publish = indentedBlock(workflow, "npm-publish", 2);
  const inventory = publish.match(/expected_names=\(([\s\S]*?)\)/u)?.[1];
  assert.ok(inventory);
  const expected = [...inventory.matchAll(/"([^"\n]+)"/gu)].map((match) => match[1]);
  assert.deepEqual(NPM_PACKAGES, expected);
  assert.equal(new Set(NPM_PACKAGES).size, NPM_PACKAGES.length);
});

test("optional Marketplace publisher proof installs only the frozen CLI before Azure login", () => {
  const workflow = readWorkflow(".github/workflows/verify-marketplace-identity.yml");
  const job = indentedBlock(workflow, "profile", 2);
  const install = job.match(
    /- name: Install frozen Marketplace verifier\n([\s\S]*?)(?=\n      -|$)/u,
  )?.[1];
  assert.ok(install, "publisher verification needs the frozen native CLI");
  assert.match(install, /if: inputs.verify_publisher/u);
  assert.match(
    install,
    /run: npm ci --prefix .github\/publishers\/marketplace --ignore-scripts --no-audit --no-fund/u,
  );
  assert.ok(job.indexOf("Install frozen Marketplace verifier") < job.indexOf("uses: azure/login@"));
  const native = job.match(
    /- name: Verify native Marketplace Azure credential chain\n([\s\S]*?)(?=\n      -|$)/u,
  )?.[1];
  assert.ok(native);
  assert.match(native, /if: inputs.verify_publisher/u);
  assert.match(native, /run: node .github\/scripts\/marketplace-profile.mjs --verify-vsce/u);
  assert.ok(job.indexOf("--verify-publisher") < job.indexOf("--verify-vsce"));
  assert.match(
    job,
    /sparse-checkout: \|\n\s+.github\/scripts\/marketplace-profile.mjs\n\s+.github\/publishers\/marketplace/u,
  );
});

// Each pull request job takes a runner slot from every other open pull
// request. A new workflow with a pull request trigger must pass the "Rule for
// new workflows" in docs/development/ci-placement.md before it joins this list.
const PULL_REQUEST_WORKFLOWS = [
  "bench.yml",
  "ci.yml",
  "codeql.yml",
  "commitlint.yml",
  "dependabot-auto-merge.yml",
  "pgo-release-profile.yml",
  "pgo-validate.yml",
  "protocol-parity.yml",
  "signing-migration.yml",
  "test-action.yml",
];

test("only reviewed workflows run on pull requests", () => {
  const workflows = listWorkflowFiles().map((file) => ({
    file,
    doc: readParsedWorkflow(join(".github/workflows", file)),
  }));
  assert.deepEqual(
    checkPullRequestTriggers(workflows, PULL_REQUEST_WORKFLOWS),
    [],
    "A workflow with a pull_request trigger must be a required check, catch a bug " +
      "that main cannot catch one commit later, or prepare the release pull request. " +
      "Read the Rule for new workflows in " +
      "docs/development/ci-placement.md, then update PULL_REQUEST_WORKFLOWS.",
  );
});

// GitHub blocks `pull_request_target` on a public repository by default, so
// the workflow runs on `pull_request`. `github.actor` names the account that
// caused the event, so the merge job must also check the author of the pull
// request.
test("the Dependabot auto-merge workflow runs on pull_request, not pull_request_target", () => {
  const doc = readParsedWorkflow(".github/workflows/dependabot-auto-merge.yml");
  assert.deepEqual(checkDependabotAutoMerge(doc, "dependabot-auto-merge.yml"), []);
});

test("the Dependabot auto-merge job runs only for a pull request that Dependabot wrote", () => {
  const doc = readParsedWorkflow(".github/workflows/dependabot-auto-merge.yml");
  assert.deepEqual(checkDependabotAutoMerge(doc, "dependabot-auto-merge.yml"), []);
});

// A grouped or security update can lack the update type, so an empty type
// must not merge.
test("Dependabot auto-merge accepts only a proven minor or patch update", async () => {
  const { runInNewContext } = await import("node:vm");
  const doc = readParsedWorkflow(".github/workflows/dependabot-auto-merge.yml");
  const step = doc.jobs["auto-merge"].steps.find(({ name }) => name === "Enable auto-merge");
  assert.ok(step, "the merge step exists");
  const condition = step.if.replaceAll("outputs.update-type", "outputs.updateType");
  const merges = (updateType) =>
    runInNewContext(condition, { steps: { meta: { outputs: { updateType } } } });
  assert.equal(merges("version-update:semver-minor"), true);
  assert.equal(merges("version-update:semver-patch"), true);
  for (const type of ["version-update:semver-major", "", undefined, "other"]) {
    assert.equal(merges(type), false, String(type));
  }
});

// GitHub adds ` (#<number>)` to the squash header, and commitlint on main
// fails for a header longer than 100 characters. For a pull request with one
// commit, the header is the commit subject, not the title.
test("Dependabot auto-merge leaves a pull request with a long squash header alone", (t) => {
  const workflow = readWorkflow(".github/workflows/dependabot-auto-merge.yml");
  const script = stepScript(indentedBlock(workflow, "auto-merge", 2), "Enable auto-merge");
  const { env } = parseWorkflow(workflow).jobs["auto-merge"].steps.find(
    ({ name }) => name === "Enable auto-merge",
  );
  assert.deepEqual(env, {
    PR_URL: "${{ github.event.pull_request.html_url }}",
    PR_TITLE: "${{ github.event.pull_request.title }}",
    PR_NUMBER: "${{ github.event.pull_request.number }}",
    PR_COMMITS: "${{ github.event.pull_request.commits }}",
    GH_REPO: "${{ github.repository }}",
    GH_TOKEN: "${{ steps.app.outputs.token || secrets.GITHUB_TOKEN }}",
  });
  const bin = mkdtempSync(join(tmpdir(), "fallow-auto-merge-"));
  t.after(() => rmSync(bin, { recursive: true, force: true }));
  const log = join(bin, "log");
  writeFileSync(
    join(bin, "gh"),
    '#!/bin/sh\necho "$1 $2" >> "$LOG"\n[ "$1" = api ] || exit 0\n[ "$API_STATUS" = 0 ] || exit 1\nprintf "%s\\n" "$SUBJECT"\n',
    { mode: 0o755 },
  );
  const calls = ({ title, subject = title, commits = "1", apiStatus = "0" }) => {
    writeFileSync(log, "");
    const run = runProcess("bash", ["--noprofile", "--norc", "-eo", "pipefail", "-c", script], {
      encoding: "utf8",
      env: {
        PATH: `${bin}:${process.env.PATH}`,
        LOG: log,
        SUBJECT: subject,
        API_STATUS: apiStatus,
        PR_TITLE: title,
        PR_NUMBER: "8250",
        PR_COMMITS: commits,
        PR_URL: "https://github.com/fallow-rs/fallow/pull/8250",
        GH_REPO: "fallow-rs/fallow",
      },
    });
    assert.equal(run.status, 0, run.stderr);
    return readFileSync(log, "utf8").trim().split("\n").filter(Boolean);
  };
  // The suffix ` (#8250)` has 8 characters.
  const fits = "x".repeat(92);
  const long = "x".repeat(93);
  const readCommits = "api repos/fallow-rs/fallow/pulls/8250/commits";
  assert.deepEqual(calls({ title: fits }), [readCommits, "pr merge"]);
  assert.deepEqual(calls({ title: long }), []);
  assert.deepEqual(calls({ title: fits, subject: long }), [readCommits]);
  assert.deepEqual(calls({ title: fits, subject: "" }), [readCommits]);
  assert.deepEqual(calls({ title: fits, apiStatus: "1" }), [readCommits]);
  assert.deepEqual(calls({ title: fits, subject: long, commits: "2" }), ["pr merge"]);
});

test("the actions path filter starts zizmor for each file that zizmor reads", () => {
  const workflow = readWorkflow(".github/workflows/ci.yml");
  const paths = listedPaths(indentedBlock(indentedBlock(workflow, "changes", 2), "actions", 12));
  assert.match(indentedBlock(workflow, "zizmor", 2), /uvx zizmor@\S+ .* \.github\/ action\.yml$/mu);
  for (const path of [".github/workflows/ci.yml", "action.yml"]) {
    assert.ok(matchesListedPath(paths, path), `the actions filter must match ${path}`);
  }
});

// The job can mint a crates.io token, so no other job may write its inputs.
test("the crate publish job restores no cache and reads the pinned toolchain", (t) => {
  const job = indentedBlock(readWorkflow(".github/workflows/release.yml"), "publish-crates", 2);
  assert.doesNotMatch(job, /uses: .*(?:setup-rust|rust-cache|actions\/cache)/u);
  assert.match(job, /toolchain: \$\{\{ steps\.resolve_rust\.outputs\.toolchain \}\}/u);
  assert.match(
    job,
    /- name: Resolve Rust toolchain from rust-toolchain\.toml\n {8}id: resolve_rust$/mu,
  );
  const script = stepScript(job, "Resolve Rust toolchain from rust-toolchain.toml");
  const cwd = mkdtempSync(join(tmpdir(), "fallow-toolchain-"));
  t.after(() => rmSync(cwd, { recursive: true, force: true }));
  const output = join(cwd, "output");
  const resolve = (manifest) => {
    writeFileSync(join(cwd, "rust-toolchain.toml"), manifest);
    writeFileSync(output, "");
    const run = runProcess("bash", ["-c", script], {
      cwd,
      encoding: "utf8",
      env: { PATH: process.env.PATH, GITHUB_OUTPUT: output },
    });
    return { status: run.status, output: readFileSync(output, "utf8") };
  };
  const manifest = readFileSync("rust-toolchain.toml", "utf8");
  const channel = manifest.match(/^channel = "([^"]+)"$/mu)[1];
  assert.deepEqual(resolve(manifest), { status: 0, output: `toolchain=${channel}\n` });
  assert.deepEqual(resolve("[toolchain]\n"), { status: 1, output: "" });
});

test("the Dependabot caller pins the org-wide workflow and passes only what it needs", () => {
  const doc = readParsedWorkflow(".github/workflows/dependabot.yml");
  assert.deepEqual(checkDependabotCaller(doc, "dependabot.yml"), []);
});

test("release reads each platform package name from a path that Node resolves as a file", () => {
  const job = indentedBlock(readWorkflow(".github/workflows/release.yml"), "npm-prep", 2);
  const step = workflowSteps(job).find((text) =>
    text.startsWith("name: Bundle README and LICENSE into platform packages"),
  );
  assert.ok(step, "missing the platform package docs step");
  // The two node commands need the full repository. The package loop needs only
  // the package manifests and the LICENSE files.
  const loop = step
    .split("\n")
    .filter((line) => !line.includes("prepare-platform-package-docs.mjs"))
    .slice(2)
    .map((line) => line.replace(/^ {10}/u, ""))
    .join("\n");
  const root = mkdtempSync(join(tmpdir(), "fallow-platform-docs-"));
  try {
    writeFileSync(join(root, "LICENSE"), "MIT License\n");
    for (const [dir, name] of [
      ["npm/darwin-arm64", "@fallow-cli/darwin-arm64"],
      ["npm/fallow", "fallow"],
      ["crates/napi/npm/darwin-arm64", "@fallow-cli/fallow-node-darwin-arm64"],
      ["crates/napi", "@fallow-cli/fallow-node"],
    ]) {
      const path = join(root, dir);
      mkdirSync(path, { recursive: true });
      writeFileSync(join(path, "package.json"), JSON.stringify({ name }));
      if (name.startsWith("@fallow-cli/")) writeFileSync(join(path, "LICENSE"), "MIT License\n");
    }
    const result = runProcess("bash", ["-e", "-c", loop], {
      cwd: root,
      encoding: "utf8",
      env: { ...process.env, GITHUB_WORKSPACE: root },
    });
    assert.equal(result.status, 0, result.stderr);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("the pull request title check lints the squash subject", () => {
  const doc = readParsedWorkflow(".github/workflows/commitlint.yml");
  const step = Object.values(parsedWorkflowJobs(doc))
    .flatMap((job) => job.steps ?? [])
    .find((entry) => entry.name === "Lint pull request title");
  assert.ok(step, "commitlint.yml must lint the pull request title");
  assert.equal(step.env?.PR_NUMBER, "${{ github.event.pull_request.number }}");
  assert.equal(step.env?.PR_HEAD_SHA, "${{ github.event.pull_request.head.sha }}");
  assert.match(
    step.run ?? "",
    /printf '%s \(#%s\)\\n' "\$PR_TITLE" "\$PR_NUMBER" \| npm run commitlint/u,
  );
  // With one commit, GitHub takes the commit subject as the squash subject.
  assert.match(step.run ?? "", /if \[ "\$PR_COMMITS" = "1" \]; then/u);
  assert.match(step.run ?? "", /git log -1 --format=%s "\$PR_HEAD_SHA"/u);
  assert.match(
    step.run ?? "",
    /printf '%s \(#%s\)\\n' "\$subject" "\$PR_NUMBER" \| npm run commitlint/u,
  );
});

test("Cargo and CI use the default test thread stack", () => {
  const variable = ["RUST", "MIN", "STACK"].join("_");
  for (const dir of [".cargo", ".github", "scripts"]) {
    for (const entry of readdirSync(dir, { recursive: true, withFileTypes: true })) {
      if (!entry.isFile()) continue;
      const path = join(entry.parentPath, entry.name);
      assert.ok(!readFileSync(path, "utf8").includes(variable), path);
    }
  }
});

test("every Linux release target turns off the eager arena commit of mimalloc", () => {
  // Every release binary uses mimalloc. On Linux its default commits arena
  // memory eagerly, which raised peak RSS by about 150% on musl. A new Linux
  // target without this flag ships with that memory cost.
  const release = readWorkflow(".github/workflows/release.yml");
  const build = parsedWorkflowJobs(parseWorkflow(release, ".github/workflows/release.yml")).build;
  const linuxEntries = matrixInclude(build).filter((entry) =>
    /linux/u.test(String(entry.target ?? entry.os ?? "")),
  );
  const linuxTargets = linuxEntries
    .map((entry) => entry.target)
    .filter((target) => typeof target === "string" && /-linux-/u.test(target));
  assert.ok(linuxTargets.length > 0, "the release build has Linux targets");
  assert.equal(linuxTargets.length, linuxEntries.length, "each Linux entry has a readable target");
  // Cargo reads these values only from the `[env]` table. A CFLAGS value in
  // the workflow would win over the config value.
  const env = readFileSync(".cargo/config.toml", "utf8")
    .split(/^\[env\]$/mu)[1]
    ?.split(/^\[/mu)[0];
  assert.ok(env, ".cargo/config.toml has an [env] table");
  assert.doesNotMatch(release, /CFLAGS_\w*linux/u, "release.yml does not override the CFLAGS");
  for (const target of linuxTargets) {
    const key = `CFLAGS_${target.replaceAll("-", "_")}`;
    assert.match(
      env,
      new RegExp(`^${key} = "(?:[^"]* )?-DMI_DEFAULT_ARENA_EAGER_COMMIT=0(?: [^"]*)?"$`, "mu"),
      `the [env] table of .cargo/config.toml sets ${key} with -DMI_DEFAULT_ARENA_EAGER_COMMIT=0`,
    );
  }
});

const listRustFiles = (dir) => {
  if (!existsSync(dir)) return [];
  const files = [];
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) files.push(...listRustFiles(path));
    else if (entry.isFile() && entry.name.endsWith(".rs")) files.push(path);
  }
  return files;
};

const crateDirByPackage = () => {
  const dirs = new Map();
  for (const entry of readdirSync("crates", { withFileTypes: true })) {
    if (!entry.isDirectory()) continue;
    const manifest = join("crates", entry.name, "Cargo.toml");
    if (!existsSync(manifest)) continue;
    const name = readFileSync(manifest, "utf8").match(/^name\s*=\s*"([^"]+)"/mu)?.[1];
    if (name) dirs.set(name, join("crates", entry.name));
  }
  return dirs;
};

const assertExactRustTestExists = (rustSource, filter, crateDir) => {
  const segments = filter.split("::");
  for (const modName of segments.slice(0, -1)) {
    assert.ok(
      new RegExp(`\\bmod\\s+${modName}\\b`, "u").test(rustSource),
      `${filter} in release-validation.yml has no matching mod ${modName} in ${crateDir}`,
    );
  }
  const fnName = segments.at(-1);
  assert.ok(
    new RegExp(`\\bfn\\s+${fnName}\\s*\\(`, "u").test(rustSource),
    `${filter} in release-validation.yml has no matching fn ${fnName}() in ${crateDir}`,
  );
};

test("the CLI size build stops at the first memory kill and names the limit", (t) => {
  const job = readParsedWorkflow(".github/workflows/release-validation.yml").jobs[
    "binary-size-build"
  ];
  // The size script strips debug information with the LLVM tools of rustc.
  assert.equal(
    job.steps.find(({ uses }) => uses?.endsWith("/setup-rust")).with.components,
    "llvm-tools",
  );

  const dir = mkdtempSync(join(tmpdir(), "fallow-size-build-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const bin = join(dir, "bin");
  mkdirSync(bin);
  const fake = (name, body) =>
    writeFileSync(join(bin, name), `#!/bin/sh\n${body}\n`, { mode: 0o755 });
  for (const name of ["df", "free"]) fake(name, "echo 1 1");
  fake("sleep", "exec /bin/sleep 0.1");
  fake("sudo", '"$@"\nif [ "$1" = mkdir ]; then cp "$FILES"/* "$2"; fi');
  fake("node", 'echo run >> "$CALLS"\ncp "$EVENTS" "$GROUP/memory.events"\nexit "$STATUS"');

  const files = join(dir, "files");
  mkdirSync(files);
  for (const name of ["io.pressure", "memory.pressure", "memory.current", "memory.swap.current"]) {
    writeFileSync(join(files, name), "0\n");
  }
  writeFileSync(join(files, "memory.peak"), "111\n");
  writeFileSync(join(files, "memory.swap.peak"), "222\n");
  writeFileSync(join(files, "memory.events"), "oom_kill 0\n");

  const build = (status, kills) => {
    const group = join(dir, `group-${status}-${kills}`);
    const calls = join(dir, `calls-${status}-${kills}`);
    const events = join(dir, "events");
    writeFileSync(events, `oom_kill ${kills}\n`);
    const run = job.steps
      .find(({ name }) => name === "Measure one CLI build")
      .run.replace("/sys/fs/cgroup/fallow-ledger", group)
      .replace(/exec nice .* node /u, "exec node ");
    const result = runProcess("bash", ["-eo", "pipefail", "-c", run], {
      encoding: "utf8",
      env: {
        ...process.env,
        PATH: `${bin}:${process.env.PATH}`,
        RUNNER_TEMP: dir,
        BUILD: "default",
        FILES: files,
        CALLS: calls,
        EVENTS: events,
        GROUP: group,
        STATUS: String(status),
      },
    });
    assert.equal(readFileSync(calls, "utf8"), "run\n", result.stderr);
    assert.equal(result.status, status, result.stderr);
    return result.stdout.match(/^::error.*$/mu)?.[0];
  };
  assert.equal(build(0, 0), undefined);
  assert.equal(build(2, 0), undefined);
  assert.match(build(2, 1), /memory\.max: 12G B, memory\.peak: 111 B, memory\.swap\.peak: 222 B/u);
});

test("every --exact Rust test in release-validation.yml exists in its crate", () => {
  // Rust's test harness exits 0 with 0 passed tests when an --exact filter
  // misses. Release-only Windows lifecycle tests must stay wired to real
  // functions and modules so a rename or cleanup PR cannot silently disable them.
  const doc = readParsedWorkflow(".github/workflows/release-validation.yml");
  const crateDirs = crateDirByPackage();
  let checked = 0;
  let cliSource = "";

  for (const step of commandSteps(doc)) {
    if (!/cargo test\b/u.test(step.run) || !/--exact\b/u.test(step.run)) continue;
    const pkg = step.run.match(/(?:-p|--package)\s+([\w-]+)/u)?.[1];
    assert.ok(pkg, `release-validation.yml --exact step must select a crate with -p:\n${step.run}`);
    const crateDir = crateDirs.get(pkg);
    assert.ok(crateDir, `unknown crate ${pkg} in release-validation.yml`);
    const rustSource = [
      ...listRustFiles(join(crateDir, "src")),
      ...listRustFiles(join(crateDir, "tests")),
    ]
      .map((file) => readFileSync(file, "utf8"))
      .join("\n");
    if (pkg === "fallow-cli") cliSource = rustSource;
    const filters = [
      ...step.run.matchAll(/\b[A-Za-z_][A-Za-z0-9_]*(?:::[A-Za-z_][A-Za-z0-9_]*)+\b/gu),
    ].map((match) => match[0]);
    assert.ok(
      filters.length > 0,
      `release-validation.yml --exact step for ${pkg} must name at least one test`,
    );
    for (const filter of filters) {
      assertExactRustTestExists(rustSource, filter, crateDir);
      checked += 1;
    }
  }

  assert.ok(
    checked >= 4,
    `expected at least 4 --exact tests in release-validation.yml, checked ${checked}`,
  );
  assert.throws(
    () =>
      assertExactRustTestExists(
        cliSource,
        "audit::missing_module::audit_orphan_sweep_keeps_live_pid_worktree",
        "crates/cli",
      ),
    /no matching mod missing_module in crates\/cli/u,
  );
});

test("release callers grant every permission of each called workflow job", () => {
  const release = readParsedWorkflow(".github/workflows/release.yml");
  const { violations, checked } = checkReusableWorkflowCallerPermissions(
    release,
    ".github/workflows/release.yml",
    readParsedWorkflow,
  );
  assert.deepEqual(violations, []);
  assert.ok(checked > 0, "release must call validation");
});

test("every workflow and composite action pins external references to a commit SHA", () => {
  const workflowViolations = listWorkflowFiles().flatMap((file) =>
    checkPinnedActionShas(readParsedWorkflow(join(".github/workflows", file)), file),
  );
  const actionViolations = listCompositeActionFiles().flatMap((file) =>
    checkPinnedActionShas(readParsedWorkflow(file), file),
  );
  assert.deepEqual([...workflowViolations, ...actionViolations], []);
});

test("every workflow declares explicit least-privilege permissions", () => {
  const violations = listWorkflowFiles().flatMap((file) =>
    checkExplicitPermissions(readParsedWorkflow(join(".github/workflows", file)), file),
  );
  assert.deepEqual(violations, []);
});

const UNRESTRICTED_CHECKOUT_WORKFLOWS = new Set([
  "ci.yml",
  "coverage.yml",
  "ecosystem-full.yml",
  "test-action.yml",
]);

test("hardened workflows and credential jobs disable checkout credential persistence", () => {
  const violations = listWorkflowFiles().flatMap((file) =>
    checkCheckoutHardening(readParsedWorkflow(join(".github/workflows", file)), file, {
      requireAllCheckouts: !UNRESTRICTED_CHECKOUT_WORKFLOWS.has(file),
    }),
  );
  assert.deepEqual(violations, []);
});

test("YAML 1.2 parser handles workflow syntax and rejects invalid documents", () => {
  const doc = parseWorkflow(
    [
      "name: Example",
      "on: [push, pull_request]",
      "permissions: {}",
      "jobs:",
      "  check:",
      "    environment: { name: release }",
      "    if: |",
      "      github.event_name == 'push'",
      "      && !cancelled()",
      "    steps:",
      "      - uses: actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1",
      "        with:",
      "          persist-credentials: false",
    ].join("\n"),
  );
  assert.deepEqual(workflowTriggers(doc), ["push", "pull_request"]);
  assert.equal(jobEnvironment(parsedWorkflowJobs(doc).check), "release");
  assert.match(parsedWorkflowJobs(doc).check.if, /!cancelled\(\)/u);

  // YAML anchors and aliases in real workflows resolve structurally.
  const actionWorkflow = readParsedWorkflow(".github/workflows/test-action.yml");
  assert.equal(
    parsedWorkflowJobs(actionWorkflow)["test-sarif"].steps.some((step) =>
      String(step.uses ?? "").startsWith("actions/download-artifact@"),
    ),
    true,
  );

  assert.throws(() => parseWorkflow("- not\n- a\n- mapping\n"), /expected a YAML mapping/u);
  assert.throws(() => parseWorkflow("on: [\n"), /unexpected end of the stream|YAMLException/u);
});

const mutateWorkflow = (file, mutate) => {
  const doc = readParsedWorkflow(join(".github/workflows", file));
  mutate(doc);
  return parseWorkflow(dumpWorkflow(doc), file);
};

test("mutation tests: unpinned action and workflow references fail SHA pinning policy", () => {
  const tagPinned = mutateWorkflow("fuzz-smoke.yml", (doc) => {
    doc.jobs["fuzz-smoke"].steps[0].uses = "actions/checkout@v7";
  });
  assert.match(
    checkPinnedActionShas(tagPinned, "fuzz-smoke.yml").join("\n"),
    /actions\/checkout@v7 must pin a 40-character commit SHA/u,
  );

  const branchPinned = mutateWorkflow("fuzz-smoke.yml", (doc) => {
    doc.jobs["fuzz-smoke"].steps[0].uses = "actions/checkout@main";
  });
  assert.match(
    checkPinnedActionShas(branchPinned, "fuzz-smoke.yml").join("\n"),
    /actions\/checkout@main must pin a 40-character commit SHA/u,
  );

  const shortSha = mutateWorkflow("fuzz-smoke.yml", (doc) => {
    doc.jobs["fuzz-smoke"].steps[0].uses = "actions/checkout@3d3c42e";
  });
  assert.match(
    checkPinnedActionShas(shortSha, "fuzz-smoke.yml").join("\n"),
    /actions\/checkout@3d3c42e must pin a 40-character commit SHA/u,
  );

  const unpinnedReusable = mutateWorkflow("dependabot.yml", (doc) => {
    const firstJob = Object.values(doc.jobs)[0];
    firstJob.uses = "fallow-rs/.github/.github/workflows/dependabot.yml@main";
  });
  assert.match(
    checkPinnedActionShas(unpinnedReusable, "dependabot.yml").join("\n"),
    /dependabot\.yml@main must pin a 40-character commit SHA/u,
  );

  const unpinnedDocker = mutateWorkflow("fuzz-smoke.yml", (doc) => {
    doc.jobs["fuzz-smoke"].steps[0].uses = "docker://alpine:3.20";
  });
  assert.match(
    checkPinnedActionShas(unpinnedDocker, "fuzz-smoke.yml").join("\n"),
    /docker:\/\/alpine:3\.20 must pin a sha256 digest/u,
  );

  const actionDoc = readParsedWorkflow(".github/actions/setup-rust/action.yml");
  const toolchainStep = actionDoc.runs.steps.find(
    (step) => typeof step.uses === "string" && step.uses.startsWith("dtolnay/rust-toolchain@"),
  );
  assert.ok(toolchainStep, "setup-rust action must pin dtolnay/rust-toolchain");
  toolchainStep.uses = "dtolnay/rust-toolchain@stable";
  const mutatedAction = parseWorkflow(
    dumpWorkflow(actionDoc),
    ".github/actions/setup-rust/action.yml",
  );
  assert.match(
    checkPinnedActionShas(mutatedAction, ".github/actions/setup-rust/action.yml").join("\n"),
    /dtolnay\/rust-toolchain@stable must pin a 40-character commit SHA/u,
  );

  const rootActionDoc = readParsedWorkflow("action.yml");
  const cacheStep = rootActionDoc.runs.steps.find(
    (step) => typeof step.uses === "string" && step.uses.startsWith("actions/cache@"),
  );
  assert.ok(cacheStep, "root action.yml must pin actions/cache");
  cacheStep.uses = "actions/cache@v4";
  const mutatedRootAction = parseWorkflow(dumpWorkflow(rootActionDoc), "action.yml");
  assert.match(
    checkPinnedActionShas(mutatedRootAction, "action.yml").join("\n"),
    /actions\/cache@v4 must pin a 40-character commit SHA/u,
  );
});

const CAPABILITY_SCHEMA_FILE = "fallow-capability-schema.json";

/**
 * The bodies of the package scripts that `line` starts, with their `pre` and
 * `post` hooks. `scriptsOf` returns the scripts of a package directory.
 */
const startedScriptBodies = (line, dir, scriptsOf, seen = new Set()) =>
  packageCommands(line, dir).flatMap(({ packageDir, name }) =>
    [`pre${name}`, name, `post${name}`].flatMap((script) => {
      const body = scriptsOf(packageDir)[script];
      const key = `${packageDir}:${script}`;
      if (body === undefined || seen.has(key)) return [];
      seen.add(key);
      return [body, ...startedScriptBodies(body, packageDir, scriptsOf, seen)];
    }),
  );

/** Each way in which a step of the release VS Code host smoke can start Cargo. */
const hostSmokeCargoStarts = (doc, scriptsOf = packageScripts) => {
  const problems = [];
  let schemaExported = false;
  for (const step of doc.jobs["vscode-host-smoke"].steps) {
    if (typeof step.run !== "string") continue;
    const commands = [
      step.run,
      ...step.run.split("\n").flatMap((line) => startedScriptBodies(line, ".", scriptsOf)),
    ];
    if (commands.some((command) => /\bcargo\b/u.test(command))) {
      problems.push(`${step.name}: calls cargo`);
    }
    if (commands.some((command) => command.includes("codegen-contracts.mjs"))) {
      const schema = step.env?.FALLOW_CODEGEN_CAPABILITY_SCHEMA;
      if (schema !== `\${{ runner.temp }}/${CAPABILITY_SCHEMA_FILE}`) {
        problems.push(`${step.name}: generates contracts without the capability schema`);
      } else if (!schemaExported) {
        problems.push(`${step.name}: no earlier step exports the capability schema on each leg`);
      }
    }
    schemaExported ||=
      step.if === undefined &&
      step.run.includes(
        `"$FALLOW_BIN" schema --format json --quiet > "$RUNNER_TEMP/${CAPABILITY_SCHEMA_FILE}"`,
      );
  }
  return problems;
};

test("the release VS Code host smoke starts no Cargo process", () => {
  const release = readParsedWorkflow(".github/workflows/release.yml");
  assert.deepEqual(hostSmokeCargoStarts(release), []);

  const mutateSteps = (mutate) =>
    hostSmokeCargoStarts(
      mutateWorkflow("release.yml", (doc) => mutate(doc.jobs["vscode-host-smoke"].steps)),
    );
  const exportStep = (steps) => steps.find((step) => step.run?.includes(CAPABILITY_SCHEMA_FILE));

  assert.equal(
    mutateSteps((steps) => {
      for (const step of steps) delete step.env?.FALLOW_CODEGEN_CAPABILITY_SCHEMA;
    }).length,
    2,
    "the Linux step and the Windows and macOS step each need the schema",
  );
  for (const mutate of [
    (steps) => steps.splice(steps.indexOf(exportStep(steps)), 1),
    (steps) => (exportStep(steps).if = "runner.os == 'Linux'"),
    (steps) => steps.push(...steps.splice(steps.indexOf(exportStep(steps)), 1)),
  ]) {
    assert.match(mutateSteps(mutate).join("\n"), /no earlier step exports/u);
  }
  assert.match(
    mutateSteps((steps) => steps.push({ name: "Extra", run: "cargo build" })).join("\n"),
    /Extra: calls cargo/u,
  );
  for (const hook of ["prebundle", "postbuild", "posttest:integration:real"]) {
    const scriptsWithHook = (dir) => ({ ...packageScripts(dir), [hook]: "cargo --version" });
    assert.deepEqual(
      hostSmokeCargoStarts(release, scriptsWithHook),
      [
        "Run exact release target VSIX host smoke on Linux: calls cargo",
        "Run exact release target VSIX host smoke: calls cargo",
      ],
      `${hook} starts Cargo in both smoke steps`,
    );
  }
});

test("mutation tests: missing or overly broad permissions fail permission policy", () => {
  const missingTop = mutateWorkflow("fuzz-smoke.yml", (doc) => {
    delete doc.permissions;
  });
  assert.match(
    checkExplicitPermissions(missingTop, "fuzz-smoke.yml").join("\n"),
    /missing top-level permissions block/u,
  );

  const writeAll = mutateWorkflow("fuzz-smoke.yml", (doc) => {
    doc.permissions = "write-all";
  });
  assert.match(
    checkExplicitPermissions(writeAll, "fuzz-smoke.yml").join("\n"),
    /permissions must be an explicit mapping/u,
  );

  const readAll = mutateWorkflow("fuzz-smoke.yml", (doc) => {
    doc.permissions = "read-all";
  });
  assert.match(
    checkExplicitPermissions(readAll, "fuzz-smoke.yml").join("\n"),
    /permissions must be an explicit mapping/u,
  );

  const topWrite = mutateWorkflow("fuzz-smoke.yml", (doc) => {
    doc.permissions = { contents: "write" };
  });
  assert.match(
    checkExplicitPermissions(topWrite, "fuzz-smoke.yml").join("\n"),
    /top-level permissions must not grant contents: write/u,
  );

  const jobWriteAll = mutateWorkflow("fuzz-smoke.yml", (doc) => {
    doc.jobs["fuzz-smoke"].permissions = "write-all";
  });
  assert.match(
    checkExplicitPermissions(jobWriteAll, "fuzz-smoke.yml").join("\n"),
    /job fuzz-smoke: permissions must be an explicit mapping/u,
  );

  const underGrantedCaller = mutateWorkflow("release.yml", (doc) => {
    const caller = Object.values(doc.jobs).find(
      (job) => typeof job.uses === "string" && job.uses.startsWith("./.github/workflows/"),
    );
    caller.permissions = {};
  });
  const callerResult = checkReusableWorkflowCallerPermissions(
    underGrantedCaller,
    ".github/workflows/release.yml",
    readParsedWorkflow,
  );
  assert.ok(callerResult.violations.length > 0, "under-granted caller must fail");
  assert.match(callerResult.violations.join("\n"), /grants none/u);
});

test("mutation tests: unsafe triggers and Dependabot bypasses fail trigger policy", () => {
  const realWorkflows = listWorkflowFiles().map((file) => ({
    file,
    doc: readParsedWorkflow(join(".github/workflows", file)),
  }));

  const withPullRequestTarget = realWorkflows.map((entry) =>
    entry.file === "ci.yml"
      ? {
          file: entry.file,
          doc: mutateWorkflow("ci.yml", (doc) => {
            doc.on.pull_request_target = { branches: ["main"] };
          }),
        }
      : entry,
  );
  assert.match(
    checkPullRequestTriggers(withPullRequestTarget, PULL_REQUEST_WORKFLOWS).join("\n"),
    /ci\.yml: pull_request_target trigger is forbidden/u,
  );

  const withSequenceTarget = realWorkflows.map((entry) =>
    entry.file === "fuzz-smoke.yml"
      ? {
          file: entry.file,
          doc: mutateWorkflow("fuzz-smoke.yml", (doc) => {
            doc.on = ["push", "pull_request_target"];
          }),
        }
      : entry,
  );
  assert.match(
    checkPullRequestTriggers(withSequenceTarget, PULL_REQUEST_WORKFLOWS).join("\n"),
    /fuzz-smoke\.yml: pull_request_target trigger is forbidden/u,
  );

  const unreviewedPr = realWorkflows.map((entry) =>
    entry.file === "fuzz-smoke.yml"
      ? {
          file: entry.file,
          doc: mutateWorkflow("fuzz-smoke.yml", (doc) => {
            doc.on.pull_request = { branches: ["main"] };
          }),
        }
      : entry,
  );
  assert.match(
    checkPullRequestTriggers(unreviewedPr, PULL_REQUEST_WORKFLOWS).join("\n"),
    /fuzz-smoke\.yml: unreviewed pull_request trigger/u,
  );

  const dependabotTarget = mutateWorkflow("dependabot-auto-merge.yml", (doc) => {
    doc.on = { pull_request_target: { branches: ["main"] } };
  });
  assert.match(
    checkDependabotAutoMerge(dependabotTarget, "dependabot-auto-merge.yml").join("\n"),
    /must not trigger on pull_request_target/u,
  );

  const dependabotMissingAuthor = mutateWorkflow("dependabot-auto-merge.yml", (doc) => {
    const firstJob = Object.values(doc.jobs)[0];
    firstJob.if = "github.actor == 'dependabot[bot]'";
  });
  assert.match(
    checkDependabotAutoMerge(dependabotMissingAuthor, "dependabot-auto-merge.yml").join("\n"),
    /pull_request\.user\.login/u,
  );

  const dependabotWrite = mutateWorkflow("dependabot-auto-merge.yml", (doc) => {
    Object.values(doc.jobs)[0].permissions = { contents: "write", "pull-requests": "read" };
  });
  assert.match(
    checkDependabotAutoMerge(dependabotWrite, "dependabot-auto-merge.yml").join("\n"),
    /must grant only pull-requests: read/u,
  );

  const dependabotCheckout = mutateWorkflow("dependabot-auto-merge.yml", (doc) => {
    Object.values(doc.jobs)[0].steps.unshift({ uses: "actions/checkout@v7" });
  });
  assert.match(
    checkDependabotAutoMerge(dependabotCheckout, "dependabot-auto-merge.yml").join("\n"),
    /must not check out the repository/u,
  );

  const dependabotSecretsInherit = mutateWorkflow("dependabot.yml", (doc) => {
    const firstJob = Object.values(doc.jobs)[0];
    firstJob.secrets = "inherit";
  });
  assert.match(
    checkDependabotCaller(dependabotSecretsInherit, "dependabot.yml").join("\n"),
    /not inherit/u,
  );

  const dependabotNoForkGuard = mutateWorkflow("dependabot.yml", (doc) => {
    const firstJob = Object.values(doc.jobs)[0];
    firstJob.if = "github.event.workflow_run.conclusion == 'success'";
  });
  assert.match(
    checkDependabotCaller(dependabotNoForkGuard, "dependabot.yml").join("\n"),
    /fork workflow_run/u,
  );
});

test("mutation tests: missing hardening fails checkout, package manager, git, and approval policies", () => {
  const missingPersistFalse = mutateWorkflow("fuzz-smoke.yml", (doc) => {
    delete doc.jobs["fuzz-smoke"].steps[0].with["persist-credentials"];
  });
  assert.match(
    checkCheckoutHardening(missingPersistFalse, "fuzz-smoke.yml").join("\n"),
    /persist-credentials: false/u,
  );

  const persistTrue = mutateWorkflow("verify-marketplace-identity.yml", (doc) => {
    const checkout = doc.jobs.profile.steps.find((step) =>
      String(step.uses ?? "").startsWith("actions/checkout@"),
    );
    checkout.with["persist-credentials"] = true;
  });
  assert.match(
    checkCheckoutHardening(persistTrue, "verify-marketplace-identity.yml", {
      requireAllCheckouts: false,
    }).join("\n"),
    /persist-credentials: false/u,
  );

  let mutatedNpmJob = null;
  const unsafeNpmCi = mutateWorkflow("ci.yml", (doc) => {
    for (const [jobName, job] of Object.entries(doc.jobs)) {
      for (const step of job.steps ?? []) {
        if (typeof step.run === "string" && /\bnpm ci\b/u.test(step.run)) {
          step.run = step.run.replace("--ignore-scripts", "");
          mutatedNpmJob = jobName;
          return;
        }
      }
    }
  });
  assert.ok(mutatedNpmJob, "ci.yml must contain an npm ci step");
  const npmViolations = checkPackageManagerHardening(unsafeNpmCi, "ci.yml", { checkNpm: true });
  assert.equal(npmViolations.length, 1);
  assert.match(
    npmViolations[0],
    new RegExp(`ci\\.yml job ${mutatedNpmJob}: npm ci permits lifecycle scripts`, "u"),
  );

  let mutatedFrozenJob = null;
  const unfrozenPnpm = mutateWorkflow("ci.yml", (doc) => {
    for (const [jobName, job] of Object.entries(doc.jobs)) {
      for (const step of job.steps ?? []) {
        if (typeof step.run === "string" && /\bpnpm install\b/u.test(step.run)) {
          step.run = step.run.replace("--frozen-lockfile", "");
          mutatedFrozenJob = jobName;
          return;
        }
      }
    }
  });
  assert.ok(mutatedFrozenJob, "ci.yml must contain a pnpm install step");
  const frozenViolations = checkPackageManagerHardening(unfrozenPnpm, "ci.yml", {
    checkPnpm: true,
  });
  assert.equal(frozenViolations.length, 1);
  assert.match(
    frozenViolations[0],
    new RegExp(`ci\\.yml job ${mutatedFrozenJob}: pnpm install resolves a new graph`, "u"),
  );

  let mutatedScriptsJob = null;
  const unsafePnpmScripts = mutateWorkflow("ci.yml", (doc) => {
    for (const [jobName, job] of Object.entries(doc.jobs)) {
      for (const step of job.steps ?? []) {
        if (typeof step.run === "string" && /\bpnpm install\b/u.test(step.run)) {
          step.run = step.run.replace("--ignore-scripts", "");
          mutatedScriptsJob = jobName;
          return;
        }
      }
    }
  });
  assert.ok(mutatedScriptsJob, "ci.yml must contain a pnpm install step");
  const pnpmScriptViolations = checkPackageManagerHardening(unsafePnpmScripts, "ci.yml", {
    checkPnpm: true,
  });
  assert.equal(pnpmScriptViolations.length, 1);
  assert.match(
    pnpmScriptViolations[0],
    new RegExp(`ci\\.yml job ${mutatedScriptsJob}: pnpm install permits lifecycle scripts`, "u"),
  );

  const missingGitConfig = mutateWorkflow("ci.yml", (doc) => {
    delete doc.env.GIT_CONFIG_COUNT;
  });
  assert.match(
    checkGitMaintenanceHardening(missingGitConfig, "ci.yml").join("\n"),
    /top-level env must set GIT_CONFIG_COUNT: '2'/u,
  );

  const nestedGitConfig = mutateWorkflow("ci.yml", (doc) => {
    doc.jobs.check.env = { ...doc.jobs.check.env, GIT_CONFIG_COUNT: "1" };
  });
  assert.match(
    checkGitMaintenanceHardening(nestedGitConfig, "ci.yml").join("\n"),
    /job check: sets GIT_CONFIG_COUNT below top-level env/u,
  );

  const missingApprovalNeed = mutateWorkflow("release.yml", (doc) => {
    doc.jobs["npm-publish"].needs = jobNeeds(doc.jobs["npm-publish"]).filter(
      (need) => need !== "release-approval",
    );
  });
  assert.match(
    checkCredentialEnvironmentApproval([
      { file: "release.yml", doc: missingApprovalNeed },
    ]).violations.join("\n"),
    /npm-publish runs in release without release-approval/u,
  );

  const blockScalarAlwaysBypass = mutateWorkflow("release.yml", (doc) => {
    doc.jobs["npm-publish"].if = "always() &&\n!inputs.auth_check\n";
  });
  assert.match(
    checkCredentialEnvironmentApproval([
      { file: "release.yml", doc: blockScalarAlwaysBypass },
    ]).violations.join("\n"),
    /npm-publish must not run when release-approval did not succeed/u,
  );

  const dynamicEnvironment = mutateWorkflow("release.yml", (doc) => {
    doc.jobs["npm-publish"].environment = "${{ inputs.target_env }}";
  });
  assert.match(
    checkCredentialEnvironmentApproval([
      { file: "release.yml", doc: dynamicEnvironment },
    ]).violations.join("\n"),
    /npm-publish names an environment in an unchecked form/u,
  );
});

const RELATIVE_JS_IMPORT =
  /^\s*(?:import|export)\s+(?:[^;]*?\s+from\s+)?["'](\.\.?\/[^"']+)["']|\bimport\(\s*["'](\.\.?\/[^"']+)["']\s*\)/gmu;

const sparseCheckoutContains = (entries, target) =>
  entries.some((entry) => {
    const normalized = entry.replace(/^\.\/+/u, "").replace(/\/+$/u, "");
    return target === normalized || target.startsWith(`${normalized}/`);
  });

const NODE_MJS_INVOCATION = /\bnode\s+(?:--[A-Za-z0-9-]+(?:=\S+)?\s+)*([A-Za-z0-9_./-]+\.mjs)\b/gu;

const checkSparseCheckoutScriptImports = (
  workflows,
  readSource = (filePath) => readFileSync(filePath, "utf8"),
) => {
  const violations = [];
  for (const { file, doc } of workflows) {
    for (const [jobName, job] of Object.entries(doc.jobs ?? {})) {
      const steps = job.steps ?? [];
      for (let i = 0; i < steps.length; i += 1) {
        const raw = steps[i].with?.["sparse-checkout"];
        if (typeof raw !== "string") continue;
        const entries = raw
          .split(/\r?\n/u)
          .map((line) => line.trim())
          .filter(Boolean);
        const queue = entries.filter((entry) => entry.endsWith(".mjs"));
        // For directory sparse-checkouts (such as `scripts`), also scan every
        // `.mjs` script that subsequent steps of the same job execute.
        for (let j = i + 1; j < steps.length; j += 1) {
          if (typeof steps[j].uses === "string" && steps[j].uses.startsWith("actions/checkout@")) {
            break;
          }
          if (typeof steps[j].run !== "string") continue;
          for (const match of steps[j].run.matchAll(NODE_MJS_INVOCATION)) {
            const target = posix.normalize(match[1]);
            if (sparseCheckoutContains(entries, target)) queue.push(target);
          }
        }
        const visited = new Set();
        while (queue.length > 0) {
          const current = queue.pop();
          if (visited.has(current)) continue;
          visited.add(current);
          const source = readSource(current);
          for (const match of source.matchAll(RELATIVE_JS_IMPORT)) {
            const specifier = match[1] ?? match[2];
            const target = posix.normalize(posix.join(posix.dirname(current), specifier));
            if (!sparseCheckoutContains(entries, target)) {
              violations.push(
                `${file} job ${jobName}: sparse-checkout includes ${current} which imports ${specifier} (${target}) outside the sparse-checkout list`,
              );
            } else if (target.endsWith(".mjs")) {
              queue.push(target);
            }
          }
        }
      }
    }
  }
  return violations;
};

test("sparse-checkout workflow blocks include every relative import of checked-out .mjs scripts", () => {
  const workflows = listWorkflowFiles().map((file) => ({
    file,
    doc: readParsedWorkflow(join(".github/workflows", file)),
  }));
  assert.deepEqual(checkSparseCheckoutScriptImports(workflows), []);

  // Mutation controls: reject both a single-file sparse-checkout script and a
  // directory sparse-checkout script that imports outside the checkout list.
  const synthetic = [
    {
      file: "synthetic.yml",
      doc: {
        jobs: {
          publish: {
            steps: [
              {
                uses: "actions/checkout@deadbeef",
                with: {
                  "sparse-checkout": "scripts/release-channel.mjs\n",
                  "sparse-checkout-cone-mode": false,
                },
              },
            ],
          },
          dirCheck: {
            steps: [
              {
                uses: "actions/checkout@deadbeef",
                with: {
                  "sparse-checkout": "scripts/agent-pick\n",
                },
              },
              {
                run: "node scripts/agent-pick/run.mjs",
              },
            ],
          },
        },
      },
    },
  ];
  assert.deepEqual(
    checkSparseCheckoutScriptImports(synthetic, (path) =>
      path === "scripts/release-channel.mjs"
        ? 'import { isDirectInvocation } from "./lib/cli-entry.mjs";'
        : 'import { isDirectInvocation } from "../lib/cli-entry.mjs";',
    ),
    [
      "synthetic.yml job publish: sparse-checkout includes scripts/release-channel.mjs which imports ./lib/cli-entry.mjs (scripts/lib/cli-entry.mjs) outside the sparse-checkout list",
      "synthetic.yml job dirCheck: sparse-checkout includes scripts/agent-pick/run.mjs which imports ../lib/cli-entry.mjs (scripts/lib/cli-entry.mjs) outside the sparse-checkout list",
    ],
  );
});
