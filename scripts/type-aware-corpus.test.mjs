import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  chmodSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { dirname, resolve } from "node:path";
import {
  corpusHome,
  fixtureDependencyEnvironment,
  stageCorpusHome,
} from "./type-aware-corpus/dependencies.mjs";
import test from "node:test";
import { fileURLToPath } from "node:url";

import { WIRE_PROTOCOL_VERSION } from "../tools/type-aware-sidecar/src/generated-protocol.mjs";

import {
  assertNoFixtureDependencyDirectories,
  candidateFeatureBucketFields,
  candidateKey,
  compareCandidateSets,
  evidenceProducerErrors,
  independentReviewDigest,
  independentReviewErrors,
  indexLedgerForRefresh,
  main,
  normalizeSupplementalOutput,
  parseArgs,
  requireCompletePublicationCorpus,
  requirePublicationGo,
  runExactSidecarRequest,
  runOrderForIteration,
  runProcess,
  selectFirstCompletedRun,
  summarizeAdjudicatedFeatureBuckets,
  validateCapabilitiesArtifactData,
  validateEvidenceProducerHash,
  validateManifest,
  validateMeasurements,
  validatePartialOutput,
  validateSupplementalArtifactData,
  verifyLedgerData,
} from "./type-aware-corpus.mjs";
import {
  assertBackendIsolation,
  fallowArgs,
  minimalEnvironment,
  selectedBackend,
} from "./type-aware-corpus/runner.mjs";
import { declaredEntryErrors, projectFallowConfig } from "./type-aware-corpus/config.mjs";
import {
  blockedProjects,
  declaredEntries,
  ignoredPaths,
  renderSummaryMarkdown,
  summaryChecks,
  typeAwareResolutionCounts,
  typeEvidenceCoverage,
} from "./type-aware-corpus/summary.mjs";

const SCRIPT_DIR = dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = resolve(SCRIPT_DIR, "..");
const SIDECAR_PACKAGE = resolve(REPO_ROOT, "tools/type-aware-sidecar/package.json");
const PROCESS_TREE_RSS_AVAILABLE =
  process.platform !== "win32" &&
  spawnSync("ps", ["-axo", "pid=,ppid=,rss="], { encoding: "utf8" }).status === 0;
const SIDECAR_TYPESCRIPT_AVAILABLE = (() => {
  try {
    createRequire(SIDECAR_PACKAGE).resolve("typescript/unstable/sync");
    return true;
  } catch {
    return false;
  }
})();
const manifest = JSON.parse(
  readFileSync(resolve(REPO_ROOT, "benchmarks/type-aware-corpus.json"), "utf8"),
);
const adjudication = JSON.parse(
  readFileSync(resolve(REPO_ROOT, "benchmarks/type-aware-adjudication.json"), "utf8"),
);

const candidate = {
  path: "src/service.ts",
  parent_name: "Service",
  member_name: "execute",
  kind: "class-method",
  line: 12,
  col: 3,
};

test("discovery retains the first completed baseline and refined runs", () => {
  const first = { candidates: [{ key: "first" }] };
  const repeated = { candidates: [{ key: "repeated" }] };

  assert.equal(selectFirstCompletedRun(null, first), first);
  assert.equal(selectFirstCompletedRun(undefined, first), first);
  assert.equal(selectFirstCompletedRun(first, repeated), first);
});

test("candidate comparison keeps contract evidence separate from confirmed use", () => {
  const classCandidate = {
    key: candidateKey("fixture", {
      path: "src/service.ts",
      parent_name: "Service",
      member_name: "execute",
      kind: "class_method",
      line: 12,
      col: 3,
    }),
    path: "src/service.ts",
    parent_name: "Service",
    member_name: "execute",
    kind: "class_method",
    line: 12,
    col: 3,
  };
  const decision = {
    decision: "contract-preserved",
    status: "complete",
    owning_projects: ["tsconfig.json"],
    contract: {
      relation: "interface-implementation",
      optional: false,
      declaration: {
        path: "src/contract.ts",
        line: 2,
        col: 2,
      },
    },
    subject: {
      path: "src/service.ts",
      owner: "Service",
      local_name: "execute",
      declaration_kind: "class_method",
      line: 12,
      col: 3,
    },
  };

  assert.deepEqual(
    compareCandidateSets("fixture", [classCandidate], [], {
      candidate_decisions: [decision],
    }),
    [
      {
        ...classCandidate,
        semantic_status: "contract-preserved",
        semantic_decision: "contract-preserved",
        semantic_completeness: "complete",
        owning_projects: ["tsconfig.json"],
        contract: decision.contract,
      },
    ],
  );
});

const writeExecutable = (root, name, source) => {
  const path = resolve(root, name);
  writeFileSync(path, source);
  chmodSync(path, 0o755);
  return path;
};

test(
  "evidence executes the exact supplied sidecar and validates its wire identity",
  { skip: process.platform === "win32" },
  () => {
    const root = mkdtempSync(resolve(tmpdir(), "fallow-exact-sidecar-"));
    try {
      const sidecar = writeExecutable(
        root,
        "sentinel-sidecar.mjs",
        [
          "#!/usr/bin/env node",
          'let input = "";',
          'process.stdin.setEncoding("utf8");',
          'process.stdin.on("data", (chunk) => { input += chunk; });',
          'process.stdin.on("end", () => {',
          "  const request = JSON.parse(input);",
          "  const results = request.queries.map((query) => ({",
          "    query_id: query.id,",
          "    operation: query.operation,",
          '    assertion: "confirmed-used",',
          '    status: "complete",',
          "    evidence: [{ path: query.symbol.path, line: 99, col: 7 }],",
          "  }));",
          "  process.stdout.write(JSON.stringify({",
          `    protocol_version: ${WIRE_PROTOCOL_VERSION},`,
          '    operation: "semantic-queries",',
          '    sidecar_version: "sentinel",',
          '    backend: "typescript-go",',
          '    backend_version: "sentinel",',
          "    results,",
          "  }));",
          "});",
          "",
        ].join("\n"),
      );
      const stdoutPath = resolve(root, "raw", "stdout.json");
      const stderrPath = resolve(root, "raw", "stderr.txt");
      const request = {
        protocol_version: WIRE_PROTOCOL_VERSION,
        operation: "semantic-queries",
        root,
        projects: [],
        evidence_limit: 40,
        queries: [
          {
            id: 42,
            operation: "symbol-use",
            symbol: { path: "sentinel.ts" },
          },
        ],
      };
      const response = runExactSidecarRequest({
        sidecarBin: sidecar,
        request,
        stdoutPath,
        stderrPath,
      });

      assert.equal(response.sidecar_version, "sentinel");
      assert.deepEqual(response.results[0].evidence, [{ path: "sentinel.ts", line: 99, col: 7 }]);
      assert.equal(JSON.parse(readFileSync(stdoutPath, "utf8")).sidecar_version, "sentinel");
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  },
);

test(
  "evidence rejects malformed, mismatched, duplicate, and timed-out sidecars",
  { skip: process.platform === "win32" },
  () => {
    const root = mkdtempSync(resolve(tmpdir(), "fallow-invalid-sidecar-"));
    const request = {
      protocol_version: WIRE_PROTOCOL_VERSION,
      operation: "semantic-queries",
      root,
      projects: [],
      evidence_limit: 40,
      queries: [{ id: 0, operation: "symbol-use", symbol: { path: "src.ts" } }],
    };
    const invoke = (sidecarBin, name, timeoutMs) =>
      runExactSidecarRequest({
        sidecarBin,
        request,
        stdoutPath: resolve(root, `${name}.stdout`),
        stderrPath: resolve(root, `${name}.stderr`),
        timeoutMs,
      });
    try {
      const malformed = writeExecutable(
        root,
        "malformed.mjs",
        '#!/usr/bin/env node\nprocess.stdin.resume(); process.stdin.on("end", () => process.stdout.write("{"));\n',
      );
      assert.throws(() => invoke(malformed, "malformed"), /invalid JSON/);

      const mismatch = writeExecutable(
        root,
        "mismatch.mjs",
        '#!/usr/bin/env node\nprocess.stdin.resume(); process.stdin.on("end", () => process.stdout.write(JSON.stringify({protocol_version:3,operation:"semantic-queries",sidecar_version:"x",backend:"typescript-go",backend_version:"x",results:[]})));\n',
      );
      assert.throws(() => invoke(mismatch, "mismatch"), /invalid provenance or envelope/);

      const validResult = {
        query_id: 0,
        operation: "symbol-use",
        status: "complete",
        evidence: [],
      };
      const validResponse = {
        protocol_version: WIRE_PROTOCOL_VERSION,
        operation: "semantic-queries",
        sidecar_version: "x",
        backend: "typescript-go",
        backend_version: "x",
        results: [validResult],
      };
      for (const [name, response, expectedError] of [
        ["null-envelope", null, /invalid provenance or envelope/],
        ["null-result", { ...validResponse, results: [null] }, /invalid query identity/],
        [
          "null-evidence",
          { ...validResponse, results: [{ ...validResult, evidence: [null] }] },
          /invalid source evidence/,
        ],
      ]) {
        const sidecar = writeExecutable(
          root,
          `${name}.mjs`,
          `#!/usr/bin/env node\nprocess.stdin.resume(); process.stdin.on("end", () => process.stdout.write(${JSON.stringify(JSON.stringify(response))}));\n`,
        );
        assert.throws(() => invoke(sidecar, name), expectedError);
      }

      const duplicate = writeExecutable(
        root,
        "duplicate.mjs",
        `#!/usr/bin/env node\nprocess.stdin.resume(); process.stdin.on("end", () => { const result={query_id:0,operation:"symbol-use",status:"complete",evidence:[]}; process.stdout.write(JSON.stringify({protocol_version:${WIRE_PROTOCOL_VERSION},operation:"semantic-queries",sidecar_version:"x",backend:"typescript-go",backend_version:"x",results:[result,result]})); });\n`,
      );
      assert.throws(() => invoke(duplicate, "duplicate"), /invalid query identity/);

      const invalidEvidence = writeExecutable(
        root,
        "invalid-evidence.mjs",
        `#!/usr/bin/env node\nprocess.stdin.resume(); process.stdin.on("end", () => process.stdout.write(JSON.stringify({protocol_version:${WIRE_PROTOCOL_VERSION},operation:"semantic-queries",sidecar_version:"x",backend:"typescript-go",backend_version:"x",results:[{query_id:0,operation:"symbol-use",status:"complete",evidence:[{path:"../escape.ts",line:0,col:-1}]}]})));\n`,
      );
      assert.throws(
        () => invoke(invalidEvidence, "invalid-evidence"),
        /project-relative path|invalid source evidence/,
      );

      const nonzero = writeExecutable(
        root,
        "nonzero.mjs",
        '#!/usr/bin/env node\nprocess.stderr.write("backend failed"); process.exit(2);\n',
      );
      assert.throws(() => invoke(nonzero, "nonzero"), /exited with 2: backend failed/);

      const timeout = writeExecutable(
        root,
        "timeout.mjs",
        '#!/usr/bin/env node\nprocess.stdin.resume(); process.stdin.on("end", () => setTimeout(() => {}, 10_000));\n',
      );
      assert.throws(() => invoke(timeout, "timeout", 50), /timed out|ETIMEDOUT/);

      const oversized = writeExecutable(
        root,
        "oversized.mjs",
        '#!/usr/bin/env node\nprocess.stdin.resume(); process.stdin.on("end", () => process.stdout.write("x".repeat(1024)));\n',
      );
      assert.throws(
        () =>
          runExactSidecarRequest({
            sidecarBin: oversized,
            request,
            stdoutPath: resolve(root, "oversized.stdout"),
            stderrPath: resolve(root, "oversized.stderr"),
            maxResponseBytes: 64,
          }),
        /maxBuffer|ENOBUFS|response bytes/,
      );
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  },
);

test("evidence producer must match the sidecar recorded by discovery", () => {
  const hash = "a".repeat(64);
  assert.doesNotThrow(() =>
    validateEvidenceProducerHash({ provenance: { sidecar: { sha256: hash } } }, hash),
  );
  assert.throws(
    () =>
      validateEvidenceProducerHash({ provenance: { sidecar: { sha256: "b".repeat(64) } } }, hash),
    /does not match discovery provenance/,
  );
});

test("ledger producer binds protocol, sidecar, and request-set provenance", () => {
  const sidecarHash = "a".repeat(64);
  const discovery = { provenance: { sidecar: { sha256: sidecarHash } } };
  const producer = {
    protocol_version: WIRE_PROTOCOL_VERSION,
    sidecar_sha256: sidecarHash,
    request_set_sha256: "b".repeat(64),
    response_set_sha256: "c".repeat(64),
  };
  assert.deepEqual(
    evidenceProducerErrors(
      discovery,
      producer,
      producer.request_set_sha256,
      producer.response_set_sha256,
    ),
    [],
  );
  assert.deepEqual(evidenceProducerErrors(discovery, { ...producer, protocol_version: 3 }), [
    `ledger evidence producer must use protocol ${WIRE_PROTOCOL_VERSION}`,
  ]);
  assert.deepEqual(
    evidenceProducerErrors(discovery, {
      ...producer,
      sidecar_sha256: "d".repeat(64),
      request_set_sha256: "invalid",
      response_set_sha256: "invalid",
    }),
    [
      "ledger evidence producer does not match discovery sidecar provenance",
      "ledger evidence producer request-set hash is invalid",
      "ledger evidence producer response-set hash is invalid",
    ],
  );
  assert.deepEqual(evidenceProducerErrors(discovery, producer, "e".repeat(64), "f".repeat(64)), [
    "ledger evidence producer request-set hash does not match the corpus requests",
    "ledger evidence producer response-set hash does not match stored responses",
  ]);
});

test("manifest contains the complete pinned accuracy and control corpus", () => {
  assert.deepEqual(validateManifest(structuredClone(manifest)), manifest);

  const invalid = structuredClone(manifest);
  invalid.projects.find(({ id }) => id === "fastify").candidate_expectation = "nonzero";
  assert.throws(() => validateManifest(invalid), /fastify\.candidate_expectation must be zero/);
});

test("the pinned corpus set holds the type definitions that corpus fixtures resolve", () => {
  const setPackage = JSON.parse(
    readFileSync(
      resolve(REPO_ROOT, "benchmarks/type-aware-corpus-dependencies/package.json"),
      "utf8",
    ),
  );
  for (const name of ["@types/jest", "@types/node", "@types/trusted-types"]) {
    assert.match(setPackage.devDependencies?.[name] ?? "", /^\d+\.\d+\.\d+$/, name);
  }
});

test("manifest ignore patterns need a reason and a non-empty unique list", () => {
  const zod = manifest.projects.find(({ id }) => id === "zod");
  assert.deepEqual(zod.ignore_patterns, ["deno/lib/**"]);

  const withIgnores = (fields) => {
    const invalid = structuredClone(manifest);
    const project = invalid.projects.find(({ id }) => id === "fastify");
    Object.assign(project, fields);
    return invalid;
  };
  assert.throws(
    () => validateManifest(withIgnores({ ignore_patterns: ["dist/**"] })),
    /fastify\.ignore_reason must be a non-empty string/,
  );
  assert.throws(
    () => validateManifest(withIgnores({ ignore_reason: "generated" })),
    /fastify\.ignore_patterns must be a non-empty array of non-empty strings/,
  );
  for (const patterns of [[], [""], [42], "dist/**"]) {
    assert.throws(
      () =>
        validateManifest(withIgnores({ ignore_patterns: patterns, ignore_reason: "generated" })),
      /fastify\.ignore_patterns must be a non-empty array of non-empty strings/,
    );
  }
  assert.throws(
    () =>
      validateManifest(
        withIgnores({ ignore_patterns: ["dist/**", "dist/**"], ignore_reason: "generated" }),
      ),
    /fastify\.ignore_patterns must be unique/,
  );
});

test("manifest entry files need a reason and a non-empty unique list", () => {
  const typescript = manifest.projects.find(({ id }) => id === "typescript");
  assert.ok(typescript.entry.includes("src/tsc/tsc.ts"));
  assert.match(typescript.entry_reason, /Herebyfile\.mjs/);

  const withEntries = (fields) => {
    const invalid = structuredClone(manifest);
    const project = invalid.projects.find(({ id }) => id === "fastify");
    Object.assign(project, fields);
    return invalid;
  };
  assert.throws(
    () => validateManifest(withEntries({ entry: ["fastify.js"] })),
    /fastify\.entry_reason must be a non-empty string/,
  );
  assert.throws(
    () => validateManifest(withEntries({ entry_reason: "build script" })),
    /fastify\.entry must be a non-empty array of non-empty strings/,
  );
  for (const entry of [[], [""], [42], "fastify.js"]) {
    assert.throws(
      () => validateManifest(withEntries({ entry, entry_reason: "build script" })),
      /fastify\.entry must be a non-empty array of non-empty strings/,
    );
  }
  assert.throws(
    () =>
      validateManifest(
        withEntries({ entry: ["fastify.js", "fastify.js"], entry_reason: "build script" }),
      ),
    /fastify\.entry must be unique/,
  );
});

test("a declared entry file must exist inside the prepared fixture", () => {
  const root = mkdtempSync(resolve(tmpdir(), "tac-entry-"));
  try {
    mkdirSync(resolve(root, "src"));
    writeFileSync(resolve(root, "src/main.ts"), "export {};\n");
    const project = (entry) => ({ id: "typescript", entry });
    assert.deepEqual(declaredEntryErrors(project(["src/main.ts"]), root), []);
    assert.deepEqual(declaredEntryErrors({ id: "fastify" }, root), []);
    assert.deepEqual(declaredEntryErrors(project(["src/gone.ts"]), root), [
      "typescript entry src/gone.ts is missing from the prepared fixture",
    ]);
    assert.deepEqual(declaredEntryErrors(project(["../outside.ts", "/abs.ts"]), root), [
      "typescript entry ../outside.ts must be a relative path inside the fixture",
      "typescript entry /abs.ts must be a relative path inside the fixture",
    ]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("the Fallow config of a project carries its entry files and ignore patterns", () => {
  assert.equal(projectFallowConfig({ id: "fastify" }), null);
  assert.deepEqual(projectFallowConfig({ id: "zod", ignore_patterns: ["deno/lib/**"] }), {
    ignorePatterns: ["deno/lib/**"],
  });
  assert.deepEqual(projectFallowConfig({ id: "typescript", entry: ["src/tsc/tsc.ts"] }), {
    entry: ["src/tsc/tsc.ts"],
  });
  assert.deepEqual(
    projectFallowConfig({ id: "both", entry: ["src/a.ts"], ignore_patterns: ["dist/**"] }),
    { entry: ["src/a.ts"], ignorePatterns: ["dist/**"] },
  );
});

test("corpus runs pass a config only for a project with entry files or ignore patterns", () => {
  assert.equal(fallowArgs("/fixture", false).includes("--config"), false);
  const args = fallowArgs("/fixture", true, "/out/fallow-config/zod.fallowrc.json");
  assert.deepEqual(args.slice(0, 5), [
    "dead-code",
    "--root",
    "/fixture",
    "--config",
    "/out/fallow-config/zod.fallowrc.json",
  ]);
  assert.ok(args.includes("--type-aware"));
});

test("manifest reports malformed containers and feature buckets without dereferencing them", () => {
  assert.throws(() => validateManifest(null), /manifest schema_version must be 1/);
  assert.throws(
    () => validateManifest({ ...manifest, projects: null }),
    /manifest must contain exactly/,
  );
  for (const buckets of [null, [null], [42]]) {
    const invalid = structuredClone(manifest);
    invalid.projects[0].feature_buckets = buckets;
    assert.throws(
      () => validateManifest(invalid),
      /feature_buckets must be an array of non-empty strings/,
    );
  }
});

test("tracked supplemental smoke is internally reproducible and review-bound", () => {
  const artifact = JSON.parse(
    readFileSync(resolve(REPO_ROOT, "benchmarks/type-aware-supplemental-smoke.json"), "utf8"),
  );
  const sourceRoot = mkdtempSync(resolve(tmpdir(), "fallow-supplemental-validation-"));
  try {
    artifact.schema_version = 6;
    artifact.project.dependency_environment = {
      dependency_installation: "ancestor-workspace",
      path_base: "fallow-workspace-root",
      dependency_root: ".",
      lockfile: "package-lock.json",
      lockfile_sha256: "c".repeat(64),
      type_declaration_tree_sha256: "d".repeat(64),
    };
    for (const run of artifact.artifacts.source_runs) {
      delete run.raw_sha256;
      run.path = `${run.mode}-${run.iteration}.json`;
      const output = {
        kind: "dead-code",
        elapsed_ms: run.iteration + 1,
        mode: run.mode,
        _meta: {
          telemetry: { analysis_run_id: `run-${run.iteration}` },
          type_aware: { elapsed_ms: run.iteration + 2, phase_timings_ms: { scan: 1 } },
        },
      };
      const sourcePath = resolve(sourceRoot, run.path);
      writeFileSync(sourcePath, `${JSON.stringify(output)}\n`);
      run.normalized_sha256 = createHash("sha256")
        .update(JSON.stringify(normalizeSupplementalOutput(output)))
        .digest("hex");
    }
    const context = {
      fallowSha256: artifact.artifacts.fallow_sha256,
      sidecarSha256: artifact.artifacts.sidecar_sha256,
      sourceRoot,
      dependencyEnvironment: artifact.project.dependency_environment,
    };
    assert.deepEqual(validateSupplementalArtifactData(artifact, adjudication, context), artifact);

    const missingSourceRuns = structuredClone(artifact);
    missingSourceRuns.artifacts.source_runs = null;
    assert.throws(
      () => validateSupplementalArtifactData(missingSourceRuns, adjudication, context),
      /requires two baseline and two refined source runs/,
    );

    assert.throws(
      () => validateSupplementalArtifactData(null, adjudication, context),
      /supplemental artifact schema_version must be 6/,
    );
    assert.throws(
      () => validateSupplementalArtifactData(artifact, adjudication, null),
      /supplemental validation requires runtime hashes and a source root/,
    );
    assert.throws(
      () =>
        validateSupplementalArtifactData(
          artifact,
          { ...adjudication, supplemental_reviews: [] },
          context,
        ),
      /counts, hashes, or review binding/,
    );

    const stale = structuredClone(artifact);
    stale.result.confirmed_candidate_keys.pop();
    assert.throws(
      () => validateSupplementalArtifactData(stale, adjudication, context),
      /counts, hashes, or review binding/,
    );

    const wrongRuntime = structuredClone(artifact);
    wrongRuntime.artifacts.fallow_sha256 = "0".repeat(64);
    assert.throws(
      () => validateSupplementalArtifactData(wrongRuntime, adjudication, context),
      /runtime hashes/,
    );

    const wrongNormalizedHash = structuredClone(artifact);
    for (const run of wrongNormalizedHash.artifacts.source_runs.filter(
      ({ mode }) => mode === "baseline",
    )) {
      run.normalized_sha256 = "0".repeat(64);
    }
    assert.throws(
      () => validateSupplementalArtifactData(wrongNormalizedHash, adjudication, context),
      /source hash/,
    );

    writeFileSync(resolve(sourceRoot, "baseline-0.json"), '{"tampered":true}\n');
    assert.throws(
      () => validateSupplementalArtifactData(artifact, adjudication, context),
      /source hash/,
    );
  } finally {
    rmSync(sourceRoot, { recursive: true, force: true });
  }
});

test("semantic capability proof cannot be neutered or reassigned to tsc and Oxlint", () => {
  const root = mkdtempSync(resolve(tmpdir(), "fallow-semantic-capabilities-"));
  const roots = {
    astro: resolve(root, "astro"),
    vitest: resolve(root, "vitest"),
  };
  try {
    for (const projectRoot of Object.values(roots)) {
      mkdirSync(projectRoot, { recursive: true });
      writeFileSync(resolve(projectRoot, "src.ts"), "export const value = 1;\n");
    }
    const evidence = () => [
      { path: "src.ts", line: 1, col: 0, excerpt: "export const value = 1;" },
    ];
    const capabilities = () => ({
      "dead-code-refinement": {
        assertion: "confirmed-used",
        confirmed_used_count: 1,
        reviewed: true,
        source_evidence: evidence(),
      },
      "semantic-symbol-trace": {
        assertion: "references-found",
        status: "complete",
        total_reference_count: 1,
        checker_evidence_count: 1,
        source_evidence: evidence(),
      },
      "public-api-surface": {
        assertion: "no-leak-confirmed",
        status: "complete",
        public_entry_sample_count: 1,
        private_type_leak_sample_count: 0,
        omissions: [],
        source_evidence: evidence(),
      },
      "semantic-impact-targeted-tests": {
        assertion: "consumers-found",
        status: "complete",
        direct_consumer_count: 1,
        targeted_test_count: 1,
        targeted_tests: [{ path: "src.ts" }],
        source_evidence: evidence(),
      },
      "public-type-coupling": {
        assertion: "coupling-found",
        status: "complete",
        summary: {
          scope: "project-local-public-signatures",
          direction: "directed",
          project_size: 2,
          distinct_coupled_files: 2,
          edge_count: 1,
          coupled_file_pct: 100,
          p50_distinct_connections: 1,
          p90_distinct_connections: 1,
          concentration: 1,
        },
        top_contributors: [{ path: "src.ts" }],
        cycles: [{ files: ["src.ts", "other.ts"] }],
        source_evidence: evidence(),
      },
    });
    const program = {
      config: "tsconfig.json",
      source: "explicit",
      status: "complete",
      source_file_count: 2,
      program_reused: true,
    };
    const artifact = {
      schema_version: 3,
      excludes: ["compiler-diagnostics", "syntax-and-style-lint-rules"],
      artifacts: {
        fallow_sha256: "a".repeat(64),
        sidecar_sha256: "b".repeat(64),
      },
      coverage: {
        capability_ids: [
          "dead-code-refinement",
          "semantic-symbol-trace",
          "public-api-surface",
          "semantic-impact-targeted-tests",
          "public-type-coupling",
        ],
        repository_count: 2,
        all_capabilities_proven_on_each_repository: true,
      },
      repositories: ["astro", "vitest"].map((id) => ({
        id,
        commit: `${id}-commit`,
        tracked_source_clean: true,
        dependency_environment: {
          dependency_installation: "ancestor-workspace",
          path_base: "fallow-workspace-root",
          dependency_root: ".",
          lockfile: "package-lock.json",
          lockfile_sha256: "c".repeat(64),
          type_declaration_tree_sha256: "d".repeat(64),
        },
        programs: {
          inspect: [program],
          coupling: [{ ...program, program_reused: false }],
        },
        capabilities: capabilities(),
      })),
    };
    const context = {
      fallowSha256: "a".repeat(64),
      sidecarSha256: "b".repeat(64),
      roots,
      commits: { astro: "astro-commit", vitest: "vitest-commit" },
      dependencyEnvironments: Object.fromEntries(
        artifact.repositories.map(({ id, dependency_environment: environment }) => [
          id,
          environment,
        ]),
      ),
    };
    assert.deepEqual(validateCapabilitiesArtifactData(artifact, context), artifact);
    assert.throws(
      () => validateCapabilitiesArtifactData({ ...artifact, repositories: null }, context),
      /requires Astro and Vitest in stable order/,
    );
    for (const [capability, field, message] of [
      ["semantic-impact-targeted-tests", "targeted_tests", /no impact or targeted-test proof/],
      ["public-type-coupling", "top_contributors", /no rich public type-coupling proof/],
      ["public-type-coupling", "cycles", /no rich public type-coupling proof/],
    ]) {
      const invalidArray = structuredClone(artifact);
      invalidArray.repositories[0].capabilities[capability][field] = null;
      assert.throws(() => validateCapabilitiesArtifactData(invalidArray, context), message);
    }
    assert.throws(
      () => validateCapabilitiesArtifactData(null, context),
      /semantic capabilities artifact schema_version must be 3/,
    );

    const missing = structuredClone(artifact);
    delete missing.repositories[0].capabilities["semantic-symbol-trace"];
    assert.throws(
      () => validateCapabilitiesArtifactData(missing, context),
      /does not contain all five semantic capabilities/,
    );

    const noCoupling = structuredClone(artifact);
    noCoupling.repositories[1].capabilities["public-type-coupling"].summary.edge_count = 0;
    assert.throws(
      () => validateCapabilitiesArtifactData(noCoupling, context),
      /no rich public type-coupling proof/,
    );

    const noTargetedTests = structuredClone(artifact);
    noTargetedTests.repositories[0].capabilities["semantic-impact-targeted-tests"].targeted_tests =
      [];
    assert.throws(
      () => validateCapabilitiesArtifactData(noTargetedTests, context),
      /no impact or targeted-test proof/,
    );

    const staleSource = structuredClone(artifact);
    staleSource.repositories[0].capabilities["public-api-surface"].source_evidence[0].excerpt =
      "stale";
    assert.throws(
      () => validateCapabilitiesArtifactData(staleSource, context),
      /source evidence no longer matches/,
    );

    const compilerDuplicate = structuredClone(artifact);
    compilerDuplicate.excludes = [];
    assert.throws(
      () => validateCapabilitiesArtifactData(compilerDuplicate, context),
      /exclude tsc and Oxlint responsibilities/,
    );
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("publication gate rejects a subset missing the zero-control projects", () => {
  const corpus = manifest.projects.map(
    ({ id, repo, ref, role, candidate_expectation, entry, ignore_patterns }) => ({
      id,
      repo,
      ref,
      role,
      candidate_expectation,
      ...(entry === undefined ? {} : { entry }),
      ...(ignore_patterns === undefined ? {} : { ignore_patterns }),
    }),
  );
  assert.doesNotThrow(() => requireCompletePublicationCorpus(manifest, { corpus }));

  const withoutEntries = corpus.map(({ entry: _entry, ...project }) => project);
  assert.throws(
    () => requireCompletePublicationCorpus(manifest, { corpus: withoutEntries }),
    /complete manifest corpus/,
  );

  const withoutIgnores = corpus.map(({ ignore_patterns: _ignored, ...project }) => project);
  assert.throws(
    () => requireCompletePublicationCorpus(manifest, { corpus: withoutIgnores }),
    /complete manifest corpus/,
  );

  const accuracyOnly = corpus.filter(({ role }) => role === "accuracy-core");
  assert.throws(
    () => requireCompletePublicationCorpus(manifest, { corpus: accuracyOnly }),
    /complete manifest corpus.*without `--project`.*run evidence before summarize/,
  );
});

test("publication gate rejects a failed focused check during verification", () => {
  const summary = { gate: { go: false, checks: { focused_cases: false } } };

  assert.throws(() => requirePublicationGo(summary, "verify"), /NO-GO.*focused_cases/);
  assert.doesNotThrow(() => requirePublicationGo(summary, "write"));
});

test("corpus harness import does not require sidecar dependencies", () => {
  const root = mkdtempSync(resolve(tmpdir(), "fallow-sidecar-import-"));
  try {
    const loader = resolve(root, "reject-typescript.mjs");
    writeFileSync(
      loader,
      'export const resolve = (specifier, context, nextResolve) => {\n  if (specifier === "typescript" || specifier.startsWith("typescript/")) throw new Error("unexpected TypeScript import");\n  return nextResolve(specifier, context);\n};\n',
    );
    const result = spawnSync(
      process.execPath,
      [
        "--experimental-loader",
        loader,
        "--input-type=module",
        "--eval",
        'await import("./scripts/type-aware-corpus.mjs")',
      ],
      { cwd: REPO_ROOT, encoding: "utf8" },
    );
    assert.equal(result.status, 0, result.stderr);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("the child environment forwards only the allowed keys and the backend selection", () => {
  const environment = minimalEnvironment("/opt/sidecar", {
    PATH: "/bin",
    FALLOW_TYPE_AWARE_BACKEND: "tsrs",
    NODE_OPTIONS: "--inspect",
  });
  assert.deepEqual(environment, {
    PATH: "/bin",
    FALLOW_FORMAT: "json",
    FALLOW_QUIET: "1",
    FALLOW_TYPE_AWARE_BACKEND: "tsrs",
    FALLOW_TYPE_AWARE_BIN: "/opt/sidecar",
  });
});

test("evidence expects the selected backend family in each sidecar response", () => {
  assert.equal(selectedBackend({}), "typescript-go");
  assert.equal(selectedBackend({ FALLOW_TYPE_AWARE_BACKEND: " tsrs " }), "tsrs");
});

test("a non-default backend never writes canonical or tracked artifacts", () => {
  const canonicalDir = resolve(REPO_ROOT, "target/type-aware-corpus");
  const tsrs = { FALLOW_TYPE_AWARE_BACKEND: "tsrs" };
  const isolated = parseArgs(["evidence", "--out-dir", resolve(REPO_ROOT, "target/corpus-tsrs")]);
  assert.doesNotThrow(() => assertBackendIsolation(isolated, canonicalDir, tsrs));
  assert.throws(
    () => assertBackendIsolation(parseArgs(["evidence"]), canonicalDir, tsrs),
    /non-canonical --out-dir/u,
  );
  const tracked = parseArgs(["summarize", "--out-dir", resolve(REPO_ROOT, "target/corpus-tsrs")]);
  assert.throws(() => assertBackendIsolation(tracked, canonicalDir, tsrs), /runs only/u);
  assert.doesNotThrow(() => assertBackendIsolation(parseArgs(["summarize"]), canonicalDir, {}));
});

test("partial runs require an isolated non-canonical output directory", () => {
  const canonical = parseArgs([
    "discover",
    "--project",
    "astro",
    "--out-dir",
    resolve(REPO_ROOT, "target/type-aware-corpus"),
  ]);
  assert.throws(() => validatePartialOutput(canonical), /non-canonical --out-dir/);

  const isolated = parseArgs([
    "discover",
    "--project",
    "astro",
    "--out-dir",
    resolve(REPO_ROOT, "target/type-aware-corpus-astro"),
  ]);
  assert.doesNotThrow(() => validatePartialOutput(isolated));
});

test(
  "focused verification executes the exact sidecar artifact it hashes",
  {
    skip:
      process.platform === "win32"
        ? "sentinel executable requires Unix permissions"
        : !SIDECAR_TYPESCRIPT_AVAILABLE
          ? "requires installed sidecar dependencies"
          : false,
  },
  async () => {
    const root = realpathSync(mkdtempSync(resolve(tmpdir(), "fallow-type-aware-sentinel-")));
    const previousTmpdir = process.env.TMPDIR;
    try {
      const sidecar = resolve(root, "sentinel-sidecar.mjs");
      writeFileSync(
        sidecar,
        '#!/usr/bin/env node\nprocess.stderr.write("sentinel sidecar executed\\n");\nprocess.exit(42);\n',
      );
      chmodSync(sidecar, 0o755);
      // `main` stages the corpus home in the temporary directory. A staged
      // home with a matching install stamp keeps the test offline and inside
      // its own folder.
      const homeBase = resolve(root, "tmp");
      mkdirSync(homeBase, { mode: 0o700 });
      process.env.TMPDIR = homeBase;
      stageCorpusHome({
        home: corpusHome(resolve(root, "artifacts"), homeBase),
        install: (directory) => mkdirSync(resolve(directory, "node_modules")),
      });
      await assert.rejects(
        () => main(["focused", "--sidecar-bin", sidecar, "--out-dir", resolve(root, "artifacts")]),
        /candidate-bearing semantic edge-case suite failed/,
      );
      assert.match(
        `${readFileSync(resolve(root, "artifacts/focused/stdout.txt"), "utf8")}\n${readFileSync(
          resolve(root, "artifacts/focused/stderr.txt"),
          "utf8",
        )}`,
        /sentinel sidecar executed/,
      );
    } finally {
      if (previousTmpdir === undefined) delete process.env.TMPDIR;
      else process.env.TMPDIR = previousTmpdir;
      rmSync(root, { recursive: true, force: true });
    }
  },
);

test("prepared fixtures reject direct and nested dependency directories", () => {
  const root = mkdtempSync(resolve(tmpdir(), "fallow-type-aware-fixture-"));
  try {
    mkdirSync(resolve(root, "node_modules"));
    assert.throws(
      () => assertNoFixtureDependencyDirectories(root, "fixture", []),
      /contains dependency directories: node_modules/,
    );
    rmSync(resolve(root, "node_modules"), { recursive: true });
    assert.throws(
      () =>
        assertNoFixtureDependencyDirectories(root, "fixture", [
          "packages/app/node_modules/",
          "packages/app/.pnpm-store/",
        ]),
      /\.pnpm-store.*node_modules|node_modules.*\.pnpm-store/,
    );
    assert.doesNotThrow(() => assertNoFixtureDependencyDirectories(root, "fixture", []));
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("fixture dependency provenance records the pinned install of the corpus home", () => {
  const home = mkdtempSync(resolve(tmpdir(), "fallow-type-aware-home-"));
  try {
    const fixture = resolve(home, "fixtures/fixture");
    mkdirSync(resolve(home, "node_modules"), { recursive: true });
    mkdirSync(fixture, { recursive: true });

    assert.deepEqual(fixtureDependencyEnvironment(fixture, "fixture", home), {
      dependency_installation: "pinned-corpus-set",
      dependency_root: realpathSync(home),
    });
    assert.throws(
      () => fixtureDependencyEnvironment(fixture, "fixture", resolve(home, "other")),
      /outside the corpus home/,
    );
    mkdirSync(resolve(home, "fixtures/node_modules"));
    assert.throws(
      () => fixtureDependencyEnvironment(fixture, "fixture", home),
      /resolves dependencies from an unapproved ancestor/,
    );
  } finally {
    rmSync(home, { recursive: true, force: true });
  }
});

test("fixture dependency provenance rejects a missing fixture or dependency install", () => {
  const home = mkdtempSync(resolve(tmpdir(), "fallow-type-aware-home-"));
  try {
    const fixture = resolve(home, "fixtures/fixture");
    assert.throws(
      () => fixtureDependencyEnvironment(fixture, "fixture", home),
      /fixture is missing: .*run prepare or supplemental first/,
    );
    mkdirSync(fixture, { recursive: true });
    assert.throws(
      () => fixtureDependencyEnvironment(fixture, "fixture", home),
      /no installed dependencies.*run prepare/,
    );
  } finally {
    rmSync(home, { recursive: true, force: true });
  }
});

test("the pinned corpus dependency set is exact and in typescript lockstep with the sidecar", () => {
  const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
  const set = resolve(repoRoot, "benchmarks/type-aware-corpus-dependencies");
  const corpusManifest = JSON.parse(readFileSync(resolve(set, "package.json"), "utf8"));
  const sidecarManifest = JSON.parse(
    readFileSync(resolve(repoRoot, "tools/type-aware-sidecar/package.json"), "utf8"),
  );
  assert.equal(corpusManifest.devDependencies.typescript, sidecarManifest.dependencies.typescript);
  for (const [name, version] of Object.entries(corpusManifest.devDependencies)) {
    assert.match(version, /^\d+\.\d+\.\d+$/u, `${name} must be an exact version`);
  }
  const settings = readFileSync(resolve(set, "pnpm-workspace.yaml"), "utf8");
  assert.match(settings, /^nodeLinker: hoisted$/mu, "the record paths need the flat layout");
  const lockfile = readFileSync(resolve(set, "pnpm-lock.yaml"), "utf8");
  for (const [name, version] of Object.entries(corpusManifest.devDependencies)) {
    assert.match(lockfile, new RegExp(`specifier: ${version}\\n\\s+version: ${version}\\n`, "u"));
    assert.ok(lockfile.includes(`'${name}':`) || lockfile.includes(`${name}:`), name);
  }
});

test("the corpus home of an artifact directory in the repository is outside it", () => {
  const repoRoot = realpathSync(resolve(dirname(fileURLToPath(import.meta.url)), ".."));
  const home = corpusHome(resolve(repoRoot, "target/type-aware-corpus"));
  assert.equal(home.startsWith(`${repoRoot}/`), false);
  assert.equal(home, corpusHome(resolve(repoRoot, "target/type-aware-corpus")));
  assert.notEqual(home, corpusHome(resolve(repoRoot, "target/other-corpus")));
  // A build cache can link `target` to a new directory between two phases.
  const scratch = mkdtempSync(resolve(tmpdir(), "fallow-type-aware-link-"));
  try {
    mkdirSync(resolve(scratch, "first"));
    mkdirSync(resolve(scratch, "second"));
    const link = resolve(scratch, "target");
    symlinkSync(resolve(scratch, "first"), link, "junction");
    const before = corpusHome(resolve(link, "corpus"));
    rmSync(link);
    symlinkSync(resolve(scratch, "second"), link, "junction");
    assert.equal(corpusHome(resolve(link, "corpus")), before);
  } finally {
    rmSync(scratch, { recursive: true, force: true });
  }
  assert.throws(
    () => stageCorpusHome({ home: resolve(repoRoot, "scripts/home"), install: () => {} }),
    /must be outside the repository/,
  );
});

test(
  "the corpus home refuses a base directory that other users can write",
  { skip: process.platform === "win32" },
  () => {
    const scratch = mkdtempSync(resolve(tmpdir(), "fallow-type-aware-shared-"));
    try {
      const base = resolve(scratch, "fallow-type-aware-corpus");
      mkdirSync(base);
      chmodSync(base, 0o777);
      assert.throws(
        () => stageCorpusHome({ home: resolve(base, "home"), install: () => {} }),
        /is writable by other users/,
      );
      chmodSync(base, 0o700);
      rmSync(base, { recursive: true });
      symlinkSync(scratch, base);
      assert.throws(
        () => stageCorpusHome({ home: resolve(base, "home"), install: () => {} }),
        /is not a real directory/,
      );
    } finally {
      rmSync(scratch, { recursive: true, force: true });
    }
  },
);

test("the corpus home installs the pinned set once and copies the sidecar runtime", () => {
  const scratch = mkdtempSync(resolve(tmpdir(), "fallow-type-aware-stage-"));
  try {
    const set = resolve(scratch, "set");
    mkdirSync(set);
    writeFileSync(resolve(set, "package.json"), '{"devDependencies":{"typescript":"7.0.2"}}\n');
    writeFileSync(resolve(set, "pnpm-lock.yaml"), "lockfileVersion: '9.0'\n");
    writeFileSync(resolve(set, "pnpm-workspace.yaml"), "nodeLinker: hoisted\n");
    const sidecarDir = resolve(scratch, "sidecar-source");
    mkdirSync(resolve(sidecarDir, "src"), { recursive: true });
    mkdirSync(resolve(sidecarDir, "node_modules/typescript"), { recursive: true });
    writeFileSync(resolve(sidecarDir, "entry.mjs"), "import './src/main.mjs';\n");
    writeFileSync(resolve(sidecarDir, "package.json"), '{"version":"1.2.3"}\n');
    writeFileSync(resolve(sidecarDir, "src/main.mjs"), "export {};\n");
    const home = resolve(scratch, "home");
    const installs = [];
    const install = (directory) => {
      installs.push(directory);
      mkdirSync(resolve(directory, "node_modules"), { recursive: true });
    };

    const sidecarBin = resolve(sidecarDir, "entry.mjs");
    const staged = stageCorpusHome({ home, sidecarBin, setDirectory: set, install });
    const stagedDir = dirname(staged);
    assert.match(stagedDir, /\/sidecar-[0-9a-f]{16}$/u);
    assert.equal(readFileSync(resolve(stagedDir, "package.json"), "utf8"), '{"version":"1.2.3"}\n');
    assert.equal(readFileSync(resolve(stagedDir, "src/main.mjs"), "utf8"), "export {};\n");
    assert.throws(() => readFileSync(resolve(stagedDir, "node_modules/typescript")), /ENOENT/);
    assert.equal(
      readFileSync(resolve(home, "pnpm-workspace.yaml"), "utf8"),
      "nodeLinker: hoisted\n",
    );

    // A second command reuses the copy of the same content and keeps its
    // files, so a running command does not lose them.
    const marker = resolve(stagedDir, "src/in-use.mjs");
    writeFileSync(marker, "export {};\n");
    assert.equal(stageCorpusHome({ home, sidecarBin, setDirectory: set, install }), staged);
    assert.equal(readFileSync(marker, "utf8"), "export {};\n");
    // A sidecar path inside the home is used as it is.
    assert.equal(stageCorpusHome({ home, sidecarBin: staged, setDirectory: set, install }), staged);
    assert.equal(readFileSync(staged, "utf8"), "import './src/main.mjs';\n");
    // A changed sidecar gets its own copy.
    writeFileSync(resolve(sidecarDir, "src/main.mjs"), "export const changed = true;\n");
    const changed = stageCorpusHome({ home, sidecarBin, setDirectory: set, install });
    assert.notEqual(changed, staged);
    assert.equal(readFileSync(marker, "utf8"), "export {};\n");

    assert.equal(stageCorpusHome({ home, setDirectory: set, install }), null);
    assert.deepEqual(installs, [home]);

    writeFileSync(resolve(set, "pnpm-lock.yaml"), "lockfileVersion: '9.0'\n# changed\n");
    stageCorpusHome({ home, setDirectory: set, install });
    assert.deepEqual(installs, [home, home]);

    // An install of another platform has another stamp and is not reused.
    writeFileSync(resolve(home, ".dependency-set.sha256"), "install of another platform");
    stageCorpusHome({ home, setDirectory: set, install });
    assert.deepEqual(installs, [home, home, home]);
  } finally {
    rmSync(scratch, { recursive: true, force: true });
  }
});

test("manifest requires every release threshold", () => {
  const invalid = structuredClone(manifest);
  delete invalid.gates.maximum_abstention;
  assert.throws(
    () => validateManifest(invalid),
    /maximum_abstention must be a non-negative number/,
  );
});

test("candidate keys are stable across object property order and path separators", () => {
  const reordered = {
    col: 3,
    line: 12,
    kind: "class-method",
    member_name: "execute",
    parent_name: "Service",
    path: "src\\service.ts",
  };

  assert.equal(candidateKey("svelte", candidate), candidateKey("svelte", reordered));
  assert.notEqual(candidateKey("svelte", candidate), candidateKey("astro", candidate));
});

test("measured run order alternates baseline and refined", () => {
  assert.deepEqual(runOrderForIteration(0), ["baseline", "refined"]);
  assert.deepEqual(runOrderForIteration(1), ["refined", "baseline"]);
  assert.deepEqual(runOrderForIteration(2), ["baseline", "refined"]);
});

test(
  "measurement captures process-tree RSS for a process shorter than the sampling interval",
  { skip: !PROCESS_TREE_RSS_AVAILABLE },
  async () => {
    const result = await runProcess(
      process.execPath,
      ["-e", "setTimeout(() => {}, 25)"],
      REPO_ROOT,
      null,
    );

    assert.equal(result.status, 0);
    assert.ok(Number.isSafeInteger(result.peak_process_tree_rss_kb));
    assert.ok(result.peak_process_tree_rss_kb > 0);
  },
);

test(
  "measurement captures the CPU time of the process tree, also of a child process",
  { skip: !PROCESS_TREE_RSS_AVAILABLE },
  async () => {
    // A fixed amount of work, so the CPU time does not depend on the machine load.
    const busy = "let x = 0; for (let i = 0; i < 4e8; i++) x += i; if (x < 0) console.log(x);";
    const result = await runProcess(
      process.execPath,
      [
        "-e",
        `require("node:child_process").spawnSync(process.execPath, ["-e", ${JSON.stringify(busy)}]);`,
      ],
      REPO_ROOT,
      null,
    );

    assert.equal(result.status, 0);
    assert.ok(result.cpu_ms >= 250, `expected the busy child in cpu_ms, got ${result.cpu_ms}`);
  },
);

test(
  "measurement keeps the CPU time of a run that ends before the first sample",
  { skip: !PROCESS_TREE_RSS_AVAILABLE },
  async () => {
    // The child reports its own CPU time; the runner must not lose the end of the run.
    const busy = [
      "let x = 0; for (let i = 0; i < 3e7; i++) x += i; if (x < 0) console.log(x);",
      "const { user, system } = process.cpuUsage();",
      "console.log(Math.round((user + system) / 1000));",
    ].join(" ");
    const result = await runProcess(process.execPath, ["-e", busy], REPO_ROOT, null);
    const ownCpuMs = Number(result.stdout.trim());

    assert.equal(result.status, 0);
    assert.ok(
      result.cpu_ms >= ownCpuMs - 20,
      `expected at least the ${ownCpuMs} ms that the child used, got ${result.cpu_ms}`,
    );
    assert.doesNotMatch(result.stderr, /^(?:real|user|sys) /mu);
  },
);

test("measurement validation requires complete paired runs", () => {
  const discovery = {
    corpus: [{ id: "one" }],
    provenance: { marker: "same" },
    projects: [{ id: "one", baseline_candidate_count: 2, refined_candidate_count: 1 }],
  };
  const runs = [];
  for (const warmup of [true, false]) {
    const iterations = warmup ? [0] : [0, 1, 2, 3];
    for (const iteration of iterations) {
      runs.push(
        {
          warmup,
          iteration,
          mode: "baseline",
          wall_ms: 1,
          cpu_ms: 1,
          peak_process_tree_rss_kb: 1,
          candidate_count: 2,
        },
        {
          warmup,
          iteration,
          mode: "refined",
          wall_ms: 2,
          cpu_ms: 2,
          peak_process_tree_rss_kb: 2,
          candidate_count: 1,
        },
      );
    }
  }
  const measurements = {
    schema_version: 1,
    corpus: discovery.corpus,
    provenance: discovery.provenance,
    warmups: 1,
    measured_pairs: 4,
    projects: [{ id: "one", runs }],
  };
  assert.doesNotThrow(() => validateMeasurements(discovery, measurements));
  assert.throws(
    () => validateMeasurements(discovery, { ...measurements, projects: null }),
    /measurements must contain every discovery project exactly once/,
  );
  const missingRuns = structuredClone(measurements);
  missingRuns.projects[0].runs = null;
  assert.throws(() => validateMeasurements(discovery, missingRuns), /incomplete run matrix/);
  assert.throws(
    () => validateMeasurements(discovery, null),
    /measurement artifact schema_version must be 1/,
  );
  const nullRun = structuredClone(measurements);
  nullRun.projects[0].runs[0] = null;
  assert.throws(() => validateMeasurements(discovery, nullRun), /warmup must be a boolean/);

  const invalidMode = structuredClone(measurements);
  invalidMode.projects[0].runs.find(({ mode }) => mode === "refined").mode = "bogus";
  assert.throws(
    () => validateMeasurements(discovery, invalidMode),
    /mode must be baseline or refined/,
  );

  const invalidWarmup = structuredClone(measurements);
  invalidWarmup.projects[0].runs[0].warmup = "false";
  assert.throws(() => validateMeasurements(discovery, invalidWarmup), /warmup must be a boolean/);

  const invalidIteration = structuredClone(measurements);
  invalidIteration.projects[0].runs.find(
    ({ warmup, mode }) => !warmup && mode === "refined",
  ).iteration = 4;
  assert.throws(
    () => validateMeasurements(discovery, invalidIteration),
    /iteration is outside its expected range/,
  );

  const noCpu = structuredClone(measurements);
  delete noCpu.projects[0].runs[0].cpu_ms;
  assert.throws(
    () => validateMeasurements(discovery, noCpu),
    process.platform === "win32"
      ? /mix process-tree CPU time and wall time/
      : /no process-tree CPU time/,
  );

  measurements.projects[0].runs.pop();
  assert.throws(() => validateMeasurements(discovery, measurements), /incomplete run matrix/);
});

test("independent review digest binds declaration and use evidence", () => {
  const entry = {
    key: "candidate-one",
    project_id: "project-one",
    semantic_status: "confirmed-used",
    candidate: {
      path: "src/client.ts",
      parent_name: "Client",
      member_name: "execute",
      kind: "class-method",
      line: 2,
      col: 2,
    },
    source_evidence: {
      declaration: { path: "src/client.ts", line: 2, col: 2, excerpt: "execute(): void {}" },
      uses: [{ path: "src/app.ts", line: 4, col: 7, excerpt: "client.execute();" }],
    },
  };
  const digest = independentReviewDigest([entry]);
  const review = {
    project_id: "project-one",
    candidate_count: 1,
    candidate_set_sha256: createHash("sha256").update("candidate-one\n").digest("hex"),
    evidence_sha256: digest,
    verdict: "approved",
  };
  assert.deepEqual(independentReviewErrors([entry], [review]), []);
  const changed = structuredClone(entry);
  changed.source_evidence.uses[0].line = 5;
  assert.notEqual(independentReviewDigest([changed]), digest);
  assert.match(
    independentReviewErrors([changed], [review])[0],
    /does not match confirmed evidence/,
  );
});

test("ledger migration keeps legacy project buckets as non-gating suggestions", () => {
  const legacy = {
    feature_buckets: ["generics", "project-references"],
    truth: "used",
  };
  assert.deepEqual(candidateFeatureBucketFields(["framework-runtime"], legacy, 1), {
    suggested_feature_buckets: ["generics", "project-references"],
    adjudicated_feature_buckets: [],
  });

  const adjudicated = {
    suggested_feature_buckets: ["generics", "project-references"],
    adjudicated_feature_buckets: ["generics"],
  };
  assert.deepEqual(
    candidateFeatureBucketFields(["framework-runtime"], adjudicated, 2),
    adjudicated,
  );
});

test("ledger refresh accepts supported schemas and preserves candidate entries", () => {
  const previousEntry = {
    key: "candidate-one",
    truth: "used",
    source_evidence: { notes: "reviewed" },
  };

  for (const schemaVersion of [1, 2]) {
    const indexed = indexLedgerForRefresh(
      { schema_version: schemaVersion, candidates: [previousEntry] },
      new Set([previousEntry.key]),
    );
    assert.equal(indexed.get(previousEntry.key), previousEntry);
  }
});

test("ledger refresh rejects an unknown schema before writing", () => {
  assert.throws(
    () => indexLedgerForRefresh({ schema_version: 3, candidates: [] }, new Set()),
    /must use schema_version 1 or 2.*Archive the old ledger or restore the discovery/s,
  );
});

test("ledger refresh rejects duplicate existing candidate keys before writing", () => {
  const duplicate = { key: "candidate-one" };
  assert.throws(
    () =>
      indexLedgerForRefresh(
        { schema_version: 2, candidates: [duplicate, structuredClone(duplicate)] },
        new Set([duplicate.key]),
      ),
    /duplicate candidate key "candidate-one".*Archive the old ledger or restore the discovery/s,
  );
});

test("ledger refresh rejects existing candidate keys absent from discovery before writing", () => {
  assert.throws(
    () =>
      indexLedgerForRefresh(
        { schema_version: 2, candidates: [{ key: "stale-candidate" }] },
        new Set(["current-candidate"]),
      ),
    /"stale-candidate" is missing from the current discovery.*Archive the old ledger or restore the discovery/s,
  );
});

test("feature bucket gate needs separate correct confirmations for distinct buckets", () => {
  const confirmed = (key, buckets) => ({
    key,
    semantic_status: "confirmed-used",
    truth: "used",
    adjudicated_feature_buckets: buckets,
  });

  assert.deepEqual(summarizeAdjudicatedFeatureBuckets([confirmed("one", ["a", "b"])]), {
    confirmed_feature_buckets: ["a", "b"],
    multiple_feature_buckets: false,
  });
  assert.deepEqual(
    summarizeAdjudicatedFeatureBuckets([confirmed("one", ["a"]), confirmed("two", ["b"])]),
    {
      confirmed_feature_buckets: ["a", "b"],
      multiple_feature_buckets: true,
    },
  );
  assert.deepEqual(
    summarizeAdjudicatedFeatureBuckets([
      confirmed("one", ["a"]),
      { ...confirmed("two", ["b"]), semantic_status: "retained" },
    ]),
    {
      confirmed_feature_buckets: ["a"],
      multiple_feature_buckets: false,
    },
  );
});

test("checked confirmation yield excludes candidates behind blocking diagnostics", () => {
  assert.deepEqual(
    typeEvidenceCoverage(127, 512, {
      abstainedCount: 134,
      unresolvedCount: 238,
      blockingDiagnosticsCount: 237,
    }),
    {
      correct_confirmed_count: 127,
      confirmation_yield: 0.248047,
      checked_candidate_count: 275,
      checked_confirmation_yield: 0.461818,
      blocking_diagnostics_count: 237,
      blocking_diagnostics_share: 0.462891,
      no_type_evidence_count: 372,
      no_type_evidence_share: 0.726563,
    },
  );
  assert.equal(
    typeEvidenceCoverage(0, 3, {
      abstainedCount: 0,
      unresolvedCount: 3,
      blockingDiagnosticsCount: 3,
    }).checked_confirmation_yield,
    null,
  );
});

test("blocked projects list each blocked program config", () => {
  assert.deepEqual(
    blockedProjects([
      {
        id: "svelte",
        type_aware: {
          abstention_reasons: { blocking_diagnostics: 79 },
          projects: [
            {
              config: "packages/svelte/tsconfig.json",
              reason_code: "blocking-diagnostics",
              blocking_diagnostic_count: 7,
            },
            { config: "tsconfig.json", reason_code: null, blocking_diagnostic_count: 0 },
          ],
        },
      },
      { id: "astro", type_aware: { abstention_reasons: {}, projects: [] } },
      { id: "vue-core" },
    ]),
    [
      {
        project_id: "svelte",
        blocked_candidate_count: 79,
        programs: [{ config: "packages/svelte/tsconfig.json", blocking_diagnostic_count: 7 }],
      },
    ],
  );
});

test("resolution counts sum abstained, unresolved and blocked candidates", () => {
  assert.deepEqual(
    typeAwareResolutionCounts([
      {
        type_aware: {
          abstained_count: 1,
          unresolved_count: 87,
          abstention_reasons: { blocking_diagnostics: 87 },
        },
      },
      { type_aware: { abstained_count: 26, unresolved_count: 0, abstention_reasons: {} } },
      {},
    ]),
    { abstainedCount: 27, unresolvedCount: 87, blockingDiagnosticsCount: 87 },
  );
});

test("the marginal CPU overhead is reported, not gated", () => {
  const checks = summaryChecks({
    coverage: {},
    featureBucketValue: {},
    isObject: () => true,
    marginalOverheadP95: 60_000,
    thresholds: { maximum_p95_marginal_overhead_ms: 5000 },
  });
  assert.equal(Object.hasOwn(checks, "marginal_overhead"), false);
});

test("type-evidence gates fail on a high blocked share or too few checked candidates", () => {
  const checks = (coverage) =>
    summaryChecks({
      coverage,
      featureBucketValue: { multiple_feature_buckets: true },
      isObject: () => true,
      thresholds: {
        maximum_blocking_diagnostics_share: 0.5,
        minimum_checked_candidates: 250,
        minimum_checked_confirmation_yield: 0.25,
      },
    });
  const passing = {
    blocking_diagnostics_share: 0.5,
    checked_candidate_count: 250,
    checked_confirmation_yield: 0.25,
  };
  const passed = checks(passing);
  assert.equal(passed.blocking_diagnostics_share, true);
  assert.equal(passed.checked_candidates, true);
  assert.equal(passed.checked_confirmation_yield, true);
  assert.equal(
    checks({ ...passing, blocking_diagnostics_share: 0.51 }).blocking_diagnostics_share,
    false,
  );
  assert.equal(
    checks({ ...passing, blocking_diagnostics_share: null }).blocking_diagnostics_share,
    false,
  );
  assert.equal(checks({ ...passing, checked_candidate_count: 249 }).checked_candidates, false);
  assert.equal(
    checks({ ...passing, checked_confirmation_yield: 0.249 }).checked_confirmation_yield,
    false,
  );
});

test("summary lists the ignored paths of each project with the reason", () => {
  const ignored = ignoredPaths([
    { id: "fastify" },
    { id: "zod", ignore_patterns: ["deno/lib/**"], ignore_reason: "Generated Deno copy." },
  ]);
  assert.deepEqual(ignored, [
    { project_id: "zod", patterns: ["deno/lib/**"], reason: "Generated Deno copy." },
  ]);
  const rendered = renderSummaryMarkdown({
    gate: { go: false },
    accuracy: { truth_counts: {} },
    performance: { marginal_overhead_ms: {} },
    value: { confirmed_feature_buckets: [] },
    ignored_paths: ignored,
  });
  assert.match(
    rendered,
    /Paths that both corpus runs ignore:\n\n- zod: `deno\/lib\/\*\*`\. Generated Deno copy\./,
  );
});

test("summary lists the declared entry files of each project with the reason", () => {
  const entries = declaredEntries([
    { id: "fastify" },
    { id: "typescript", entry: ["src/tsc/tsc.ts"], entry_reason: "Build entry." },
  ]);
  assert.deepEqual(entries, [
    { project_id: "typescript", entry: ["src/tsc/tsc.ts"], reason: "Build entry." },
  ]);
  const rendered = renderSummaryMarkdown({
    gate: { go: false },
    accuracy: { truth_counts: {} },
    performance: { marginal_overhead_ms: {} },
    value: { confirmed_feature_buckets: [] },
    declared_entries: entries,
  });
  assert.match(
    rendered,
    /Entry files that both corpus runs declare:\n\n- typescript: `src\/tsc\/tsc\.ts`\. Build entry\./,
  );
});

test("summary reports bounded evidence without claiming corpus-wide recall", () => {
  const rendered = renderSummaryMarkdown({
    gate: { go: true },
    accuracy: {
      candidate_count: 10,
      truth_counts: { used: 4 },
      correct_confirmed_count: 3,
      confirmation_precision: 1,
      confirmation_yield: 0.3,
      checked_candidate_count: 6,
      checked_confirmation_yield: 0.5,
      blocking_diagnostics_count: 4,
      no_type_evidence_count: 5,
      no_type_evidence_share: 0.5,
      blocked_projects: [
        {
          project_id: "svelte",
          blocked_candidate_count: 4,
          programs: [{ config: "tsconfig.json", blocking_diagnostic_count: 2 }],
        },
      ],
      adjudicated_truth_coverage: 0.4,
      correct_unused_retention: 1,
      abstention: 0.2,
      blocking_diagnostics_share: 0.4,
    },
    performance: {
      marginal_overhead_ms: { median: 10, p95: 20 },
    },
    value: {
      confirmed_repository_count: 2,
      confirmed_feature_buckets: ["exact-symbol-use", "generic-inheritance"],
    },
  });

  assert.match(rendered, /Confirmed as used: 3 of 10 candidates \(confirmation yield 0.3\)/);
  assert.doesNotMatch(rendered, /Paths that both corpus runs ignore/);
  assert.match(rendered, /Checked confirmation yield \(gate\): 0.5 over 6 checked candidates/);
  assert.match(rendered, /without type evidence \(abstained or unresolved\): 5 \(share 0.5\)/);
  assert.match(rendered, /- svelte: 4 blocked candidates; `tsconfig.json` \(2 diagnostics\)/);
  assert.match(rendered, /Independently adjudicated truth coverage: 0.4/);
  assert.match(rendered, /Candidates behind blocking diagnostics: 4 \(share 0.4\)/);
  assert.match(rendered, /No corpus-wide recall is claimed/);
  assert.doesNotMatch(rendered, /Used recall/);
});

test("ledger verifier requires truth and complete source evidence for every candidate", () => {
  const key = candidateKey("svelte", candidate);
  const discovery = {
    schema_version: 1,
    projects: [
      {
        id: "svelte",
        candidates: [{ key, ...candidate, semantic_status: "confirmed-used" }],
      },
    ],
  };
  const incomplete = {
    schema_version: 2,
    candidates: [
      {
        key,
        project_id: "svelte",
        candidate,
        semantic_status: "confirmed-used",
        truth: "pending",
        suggested_feature_buckets: ["generics"],
        adjudicated_feature_buckets: [],
        source_evidence: {
          declaration: {
            path: candidate.path,
            line: candidate.line,
            col: candidate.col,
            excerpt: "execute() {}",
          },
          uses: [],
          notes: null,
        },
      },
    ],
  };

  assert.deepEqual(verifyLedgerData(discovery, incomplete), [
    `${key}: at least one explicitly adjudicated feature bucket is required`,
    `${key}: every confirmed removal must be adjudicated used`,
    `${key}: truth must be used, preserved, unused, or indeterminate`,
    `${key}: used or confirmed candidates require concrete use evidence`,
  ]);

  const complete = structuredClone(incomplete);
  complete.candidates[0].truth = "used";
  complete.candidates[0].adjudicated_feature_buckets = ["generics"];
  complete.candidates[0].source_evidence.uses.push({
    path: "src/consumer.ts",
    line: 8,
    col: 4,
    excerpt: "service.execute();",
  });
  assert.deepEqual(verifyLedgerData(discovery, complete), []);

  delete complete.candidates[0].suggested_feature_buckets;
  assert.deepEqual(verifyLedgerData(discovery, complete), []);

  assert.deepEqual(verifyLedgerData(discovery, { ...complete, schema_version: 1 }), [
    "ledger schema_version 1 is outdated; run `npm run type-aware:corpus -- evidence` to migrate it",
  ]);
});
