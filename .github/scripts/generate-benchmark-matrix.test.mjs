import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

import {
  allFastTargets,
  changedFilesFromEnvironment,
  selectFastTargets,
} from "./generate-benchmark-matrix.mjs";

const names = (targets) => targets.map((target) => target.bench).toSorted();

test("manual and merge queue runs select every fast benchmark", () => {
  assert.deepEqual(names(selectFastTargets(null)), names(allFastTargets()));
});

test("global benchmark files select every fast benchmark", () => {
  assert.deepEqual(
    names(selectFastTargets([".github/workflows/bench.yml"])),
    names(allFastTargets()),
  );
  assert.deepEqual(
    names(selectFastTargets(["crates/benchmarks/Cargo.toml"])),
    names(allFastTargets()),
  );
  assert.deepEqual(
    names(selectFastTargets(["crates/benchmarks/benches/support/threads.rs"])),
    names(allFastTargets()),
  );
});

test("similar-code changes select the similar-code shard", () => {
  assert.deepEqual(names(selectFastTargets(["crates/engine/benches/similar_code.rs"])), [
    "component_engine",
    "duplication_detect",
    "lsp_save_publish",
    "programmatic_stable",
    "realistic_monorepo",
    "similar_code",
  ]);
  assert.ok(
    names(selectFastTargets(["crates/engine/src/similar_code.rs"])).includes("similar_code"),
  );
});

test("output-only changes select the output component and API stable surface", () => {
  assert.deepEqual(names(selectFastTargets(["crates/output/src/health.rs"])), [
    "component_engine",
    "component_output",
    "programmatic_stable",
  ]);
  assert.deepEqual(names(selectFastTargets(["crates/cli/src/cli_report.rs"])), [
    "component_output",
  ]);
  assert.deepEqual(names(selectFastTargets(["crates/cli/src/report/github_summary.rs"])), [
    "component_output",
  ]);
});

test("graph changes select graph-sensitive targets", () => {
  assert.deepEqual(names(selectFastTargets(["crates/graph/src/project.rs"])), [
    "analysis",
    "component_engine",
    "component_graph",
    "lsp_save_publish",
    "programmatic_stable",
    "realistic_monorepo",
  ]);
});

test("LSP changes select the save-to-publish lab", () => {
  assert.deepEqual(names(selectFastTargets(["crates/lsp/src/lib.rs"])), ["lsp_save_publish"]);
  assert.deepEqual(names(selectFastTargets(["crates/benchmarks/benches/lsp_save_publish.rs"])), [
    "lsp_save_publish",
  ]);
  assert.deepEqual(names(selectFastTargets(["crates/lsp/src/editor/mod.rs"])), [
    "lsp_save_publish",
    "programmatic_stable",
  ]);
});

test("component bench file changes select the matching shard", () => {
  assert.deepEqual(names(selectFastTargets(["crates/benchmarks/benches/component_config.rs"])), [
    "component_config",
  ]);
  assert.deepEqual(names(selectFastTargets(["crates/benchmarks/benches/component_engine.rs"])), [
    "component_engine",
  ]);
  assert.deepEqual(names(selectFastTargets(["crates/benchmarks/benches/component_cache.rs"])), [
    "component_cache",
  ]);
  assert.deepEqual(names(selectFastTargets(["crates/benchmarks/benches/realistic_monorepo.rs"])), [
    "realistic_monorepo",
  ]);
  assert.deepEqual(names(selectFastTargets(["crates/benchmarks/src/monorepo/mod.rs"])), [
    "realistic_monorepo",
  ]);
});

test("discovery changes select the entry point discovery shard", () => {
  assert.deepEqual(names(selectFastTargets(["crates/core/src/discover/entry_points.rs"])), [
    "analysis",
    "component_engine",
    "entry_point_discovery",
    "lsp_save_publish",
    "programmatic_stable",
    "realistic_monorepo",
    "representative_sources",
  ]);
  assert.ok(
    names(selectFastTargets(["crates/core/benches/entry_point_discovery.rs"])).includes(
      "entry_point_discovery",
    ),
  );
});

test("health ingestion and CRAP scoring changes select engine benchmark coverage", () => {
  for (const file of [
    "crates/engine/src/health/coverage_settings.rs",
    "crates/engine/src/health/scoring.rs",
  ]) {
    assert.deepEqual(names(selectFastTargets([file])), [
      "component_engine",
      "duplication_detect",
      "lsp_save_publish",
      "programmatic_stable",
      "realistic_monorepo",
    ]);
  }
});

test("stable CLI production changes select the stable programmatic shard", () => {
  for (const file of [
    "crates/cli/src/audit.rs",
    "crates/cli/src/audit_brief.rs",
    "crates/cli/src/audit_decision_surface_run.rs",
    "crates/cli/src/audit_focus.rs",
    "crates/cli/src/audit_output.rs",
    "crates/cli/src/audit_review_deltas.rs",
    "crates/cli/src/audit_routing.rs",
    "crates/cli/src/audit_walkthrough.rs",
    "crates/cli/src/audit_weakening.rs",
    "crates/cli/src/check/mod.rs",
    "crates/cli/src/fix/mod.rs",
    "crates/cli/src/init.rs",
    "crates/cli/src/inspect.rs",
    "crates/cli/src/json_style.rs",
    "crates/cli/src/lib.rs",
    "crates/cli/src/list.rs",
    "crates/cli/src/onboarding.rs",
    "crates/cli/src/output_runtime.rs",
    "crates/cli/src/rule_pack/mod.rs",
    "crates/cli/src/security.rs",
    "crates/cli/src/viz/command.rs",
    "crates/viz/src/render.rs",
    "crates/cli/src/watch.rs",
  ]) {
    assert.deepEqual(names(selectFastTargets([file])), ["programmatic_stable"]);
  }
});

test("local runtime coverage analysis changes select the stable programmatic shard", () => {
  for (const file of [
    "crates/coverage-runner/src/coverage/analyze.rs",
    "crates/coverage-runner/src/coverage/mod.rs",
    "crates/coverage-runner/src/health/coverage.rs",
    "crates/cli/src/health/mod.rs",
  ]) {
    assert.deepEqual(names(selectFastTargets([file])), ["programmatic_stable"]);
  }
});

test("trace API, companion and benchmark changes select the stable programmatic shard", () => {
  for (const file of [
    "crates/engine/src/programmatic/runtime/trace.rs",
    "crates/engine/src/programmatic/runtime_json.rs",
  ]) {
    assert.deepEqual(names(selectFastTargets([file])), [
      "component_engine",
      "duplication_detect",
      "lsp_save_publish",
      "programmatic_stable",
      "realistic_monorepo",
    ]);
  }
  for (const file of [
    "crates/type-aware/src/lib.rs",
    "crates/similar/src/lib.rs",
    "crates/benchmarks/benches/programmatic_stable.rs",
  ]) {
    assert.deepEqual(names(selectFastTargets([file])), ["programmatic_stable"]);
  }
});

test("unrelated files select no benchmark shards", () => {
  assert.deepEqual(names(selectFastTargets(["README.md"])), []);
});

test("changed files can be injected for local tests", () => {
  const files = changedFilesFromEnvironment({
    BENCH_CHANGED_FILES: "crates/output/src/lib.rs\nREADME.md\n",
  });

  assert.deepEqual(files, ["crates/output/src/lib.rs", "README.md"]);
});

test("scheduled and manual runs select every fast shard", () => {
  // The nightly run is the main baseline. It must not narrow the matrix to the
  // files of the last commit.
  for (const event of ["schedule", "workflow_dispatch"]) {
    const files = changedFilesFromEnvironment({ GITHUB_EVENT_NAME: event });
    assert.equal(files, null, event);
    assert.deepEqual(names(selectFastTargets(files)), names(allFastTargets()), event);
  }
});

test("a CI run of generate-benchmark-matrix.mjs prints the matrix for the changed files", () => {
  const repoRoot = fileURLToPath(new URL("../..", import.meta.url));
  const result = spawnSync(process.execPath, [".github/scripts/generate-benchmark-matrix.mjs"], {
    cwd: repoRoot,
    encoding: "utf8",
    env: {
      PATH: process.env.PATH,
      BENCH_CHANGED_FILES: "crates/benchmarks/benches/component_cache.rs\n",
    },
  });

  assert.equal(result.status, 0, result.stderr);
  assert.deepEqual(JSON.parse(result.stdout), [
    {
      label: "cache component",
      cache_key: "component-cache",
      package: "fallow-benchmarks",
      bench: "component_cache",
    },
  ]);
});
