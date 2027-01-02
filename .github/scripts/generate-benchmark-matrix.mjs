#!/usr/bin/env node

import { execFileSync } from "node:child_process";
import process from "node:process";
import { isDirectInvocation } from "./cli-entry.mjs";

export const FAST_BENCHMARKS = [
  {
    label: "core analysis",
    cache_key: "core-analysis",
    package: "fallow-core",
    bench: "analysis",
    paths: [
      "crates/core/",
      "crates/config/",
      "crates/extract/",
      "crates/graph/",
      "crates/security/",
      "crates/io/",
      "crates/types/",
    ],
  },
  {
    label: "core entry point discovery",
    cache_key: "core-entry-point-discovery",
    package: "fallow-core",
    bench: "entry_point_discovery",
    paths: [
      "crates/core/benches/entry_point_discovery.rs",
      "crates/core/benches/helpers.rs",
      "crates/core/src/discover/",
    ],
  },
  {
    label: "engine duplication detect",
    cache_key: "engine-duplication-detect",
    package: "fallow-engine",
    bench: "duplication_detect",
    paths: ["crates/engine/", "crates/extract/", "crates/io/", "crates/types/"],
  },
  {
    label: "engine similar code",
    cache_key: "engine-similar-code",
    package: "fallow-engine",
    bench: "similar_code",
    paths: ["crates/engine/benches/similar_code.rs", "crates/engine/src/similar_code.rs"],
  },
  {
    label: "stable programmatic API",
    cache_key: "programmatic-stable",
    package: "fallow-benchmarks",
    bench: "programmatic_stable",
    paths: [
      "crates/type-aware/",
      "crates/similar/",
      "crates/benchmarks/benches/programmatic_stable.rs",
      "crates/lsp/src/editor/",
      "crates/cli/src/audit.rs",
      "crates/cli/src/audit_brief.rs",
      "crates/cli/src/audit_decision_surface_run.rs",
      "crates/cli/src/audit_focus.rs",
      "crates/cli/src/audit_output.rs",
      "crates/cli/src/audit_review_deltas.rs",
      "crates/cli/src/audit_routing.rs",
      "crates/cli/src/audit_walkthrough.rs",
      "crates/cli/src/audit_weakening.rs",
      "crates/cli/src/check/",
      "crates/coverage-runner/src/coverage/analyze.rs",
      "crates/coverage-runner/src/coverage/mod.rs",
      "crates/cli/src/fix/",
      "crates/coverage-runner/src/health/coverage.rs",
      "crates/coverage-runner/src/health/coverage_remap.rs",
      "crates/cli/src/health/mod.rs",
      "crates/cli/src/init.rs",
      "crates/cli/src/inspect.rs",
      "crates/cli/src/json_style.rs",
      "crates/cli/src/lib.rs",
      "crates/cli/src/list.rs",
      "crates/cli/src/onboarding.rs",
      "crates/cli/src/output_runtime.rs",
      "crates/cli/src/rule_pack/",
      "crates/cli/src/security.rs",
      "crates/cli/src/viz/",
      "crates/viz/",
      "crates/cli/src/watch.rs",
      "crates/config/",
      "crates/core/",
      "crates/engine/",
      "crates/extract/",
      "crates/graph/",
      "crates/output/",
      "crates/report-protocol/",
      "crates/security/",
      "crates/io/",
      "crates/types/",
    ],
  },
  {
    label: "representative sources",
    cache_key: "representative-sources",
    package: "fallow-benchmarks",
    bench: "representative_sources",
    paths: [
      "crates/benchmarks/benches/representative_sources.rs",
      "crates/benchmarks/fixtures/",
      "crates/core/",
      "crates/extract/",
      "crates/io/",
      "crates/types/",
    ],
  },
  {
    label: "config component",
    cache_key: "component-config",
    package: "fallow-benchmarks",
    bench: "component_config",
    paths: ["crates/benchmarks/benches/component_config.rs", "crates/config/"],
  },
  {
    label: "engine component",
    cache_key: "component-engine",
    package: "fallow-benchmarks",
    bench: "component_engine",
    paths: [
      "crates/benchmarks/benches/component_engine.rs",
      "crates/config/",
      "crates/core/",
      "crates/engine/",
      "crates/extract/",
      "crates/graph/",
      "crates/output/",
      "crates/report-protocol/",
      "crates/io/",
      "crates/types/",
    ],
  },
  {
    label: "cache component",
    cache_key: "component-cache",
    package: "fallow-benchmarks",
    bench: "component_cache",
    paths: [
      "crates/benchmarks/benches/component_cache.rs",
      "crates/extract/",
      "crates/io/",
      "crates/types/",
    ],
  },
  {
    label: "graph component",
    cache_key: "component-graph",
    package: "fallow-benchmarks",
    bench: "component_graph",
    paths: [
      "crates/benchmarks/benches/component_graph.rs",
      "crates/config/",
      "crates/graph/",
      "crates/io/",
      "crates/types/",
    ],
  },
  {
    label: "output component",
    cache_key: "component-output",
    package: "fallow-benchmarks",
    bench: "component_output",
    paths: [
      "crates/benchmarks/benches/component_output.rs",
      "crates/cli/src/cli_report.rs",
      "crates/cli/src/report/",
      "crates/output/",
      "crates/report-protocol/",
      "crates/io/",
      "crates/types/",
    ],
  },
  {
    label: "LSP save-to-publish",
    cache_key: "lsp-save-publish",
    package: "fallow-benchmarks",
    bench: "lsp_save_publish",
    paths: [
      "crates/benchmarks/benches/lsp_save_publish.rs",
      "crates/config/",
      "crates/core/",
      "crates/engine/",
      "crates/extract/",
      "crates/graph/",
      "crates/lsp/",
      "crates/io/",
      "crates/types/",
    ],
  },
  {
    label: "realistic monorepo",
    cache_key: "realistic-monorepo",
    package: "fallow-benchmarks",
    bench: "realistic_monorepo",
    paths: [
      "crates/benchmarks/src/",
      "crates/benchmarks/benches/realistic_monorepo.rs",
      "crates/config/",
      "crates/core/",
      "crates/engine/",
      "crates/extract/",
      "crates/graph/",
      "crates/io/",
      "crates/types/",
    ],
  },
];

export const GLOBAL_BENCHMARK_FILES = [
  ".github/actions/setup-rust/",
  ".github/scripts/generate-benchmark-matrix.mjs",
  ".github/scripts/generate-benchmark-matrix.test.mjs",
  ".github/workflows/bench.yml",
  "Cargo.lock",
  "Cargo.toml",
  "crates/benchmarks/Cargo.toml",
  "crates/benchmarks/benches/support/",
  "scripts/check-benchmark-harness.py",
  "rust-toolchain.toml",
];

const printableTarget = ({ label, cache_key, package: packageName, bench }) => ({
  label,
  cache_key,
  package: packageName,
  bench,
});

const pathMatches = (file, pattern) => file === pattern || file.startsWith(pattern);

export const allFastTargets = () => FAST_BENCHMARKS.map(printableTarget);

export const selectFastTargets = (changedFiles) => {
  if (changedFiles === null) {
    return allFastTargets();
  }

  const files = [...new Set(changedFiles)].filter(Boolean).toSorted();
  if (files.length === 0) {
    return [];
  }

  if (files.some((file) => GLOBAL_BENCHMARK_FILES.some((pattern) => pathMatches(file, pattern)))) {
    return allFastTargets();
  }

  return FAST_BENCHMARKS.filter((target) =>
    files.some((file) => target.paths.some((pattern) => pathMatches(file, pattern))),
  ).map(printableTarget);
};

const git = (args) =>
  execFileSync("git", args, { encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] });

const changedFilesFromRange = (range) =>
  git(["diff", "--name-only", "--diff-filter=ACMRTUXB", range])
    .split("\n")
    .map((line) => line.trim())
    .filter(Boolean);

export const changedFilesFromEnvironment = (env = process.env) => {
  if (env.BENCH_CHANGED_FILES !== undefined) {
    return env.BENCH_CHANGED_FILES.split(/\r?\n/)
      .map((line) => line.trim())
      .filter(Boolean);
  }

  const eventName = env.GITHUB_EVENT_NAME ?? "";
  if (
    eventName === "workflow_dispatch" ||
    eventName === "merge_group" ||
    eventName === "schedule"
  ) {
    return null;
  }

  try {
    if (eventName === "pull_request" && env.GITHUB_BASE_REF) {
      git(["fetch", "--no-tags", "--depth=1", "origin", env.GITHUB_BASE_REF]);
      return changedFilesFromRange(`origin/${env.GITHUB_BASE_REF}...HEAD`);
    }

    if (eventName === "push" && env.BENCH_EVENT_BEFORE) {
      return changedFilesFromRange(`${env.BENCH_EVENT_BEFORE}..HEAD`);
    }

    return changedFilesFromRange("HEAD^..HEAD");
  } catch (error) {
    console.error(
      `Could not determine changed files, running all fast benchmarks: ${error.message}`,
    );
    return null;
  }
};

const printMatrix = (targets) => {
  process.stdout.write(`${JSON.stringify(targets)}\n`);
};

export const main = (argv = process.argv.slice(2), env = process.env) => {
  if (argv.includes("--all")) {
    printMatrix(allFastTargets());
    return;
  }

  const changedFiles = changedFilesFromEnvironment(env);
  printMatrix(selectFastTargets(changedFiles));
};

if (isDirectInvocation(import.meta.url)) {
  main();
}
