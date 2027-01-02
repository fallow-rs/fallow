import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import {
  cpSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";
import { summaryChecks, zeroControlProjectsClean } from "./type-aware-corpus/summary.mjs";
import { corpusHome, stageCorpusHome } from "./type-aware-corpus/dependencies.mjs";

const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const source = (member) => ({
  path: "src/service.ts",
  parent_name: "Service",
  member_name: member,
  kind: "class_method",
  line: member === "used" ? 2 : 3,
  col: 3,
});
const decision = (member, outcome) => ({
  subject: {
    path: "src/service.ts",
    owner: "Service",
    local_name: member,
    declaration_kind: "class_method",
    line: member === "used" ? 2 : 3,
    col: 3,
  },
  decision: outcome,
  status: "complete",
  owning_projects: ["tsconfig.json"],
  reason_code: null,
  closed_world_eligible: false,
});
const metadata = (confirmed, promoted) => ({
  candidate_count: Number(confirmed) + Number(promoted),
  confirmed_used_count: Number(confirmed),
  contract_preserved_count: 0,
  no_static_references_count: Number(promoted),
  fix_eligible_count: 0,
  unresolved_count: 0,
  abstained_count: 0,
  abstention_reasons: {
    no_project: 0,
    ambiguous_project: 0,
    blocking_diagnostics: 0,
    svelte_virtual_module_exports: 0,
    unknown_symbol: 0,
    unsupported_syntax: 0,
    capacity: 0,
  },
  candidate_decisions: [
    ...(confirmed ? [decision("used", "confirmed-used")] : []),
    ...(promoted ? [decision("unused", "confirmed-no-static-references")] : []),
  ],
});
const report = (members, typeAware) => ({
  kind: "dead-code",
  protocol_version: 1,
  summary: {
    total_findings: members.length,
    by_rule: members.length > 0 ? { "unused-class-member": members.length } : {},
  },
  findings: members.map((member) => ({ rule: "unused-class-member", details: source(member) })),
  ...(typeAware && { _meta: { type_aware: typeAware } }),
});
const run = (binary, args, cwd, env = process.env) =>
  spawnSync(binary, args, { cwd, encoding: "utf8", env, timeout: 30_000 });
const requireSuccess = (result) =>
  assert.equal(result.status, 0, `${result.stdout}\n${result.stderr}`);

const sandbox = (t) => {
  const root = realpathSync(mkdtempSync(resolve(tmpdir(), "fallow-corpus-discovery-")));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  // The script makes its corpus homes in the temporary directory. A separate
  // one keeps them out of the shared directory and outside the sandbox.
  const homeBase = realpathSync(mkdtempSync(resolve(tmpdir(), "fallow-corpus-home-")));
  t.after(() => rmSync(homeBase, { recursive: true, force: true }));
  const env = { ...process.env, TMPDIR: homeBase, TMP: homeBase, TEMP: homeBase };
  for (const path of [
    "scripts/type-aware-corpus.mjs",
    "scripts/type-aware-corpus",
    "scripts/cargo-target.mjs",
    "scripts/lib/cli-entry.mjs",
    "scripts/lib/fallow-report.mjs",
    "tools/type-aware-sidecar/src/generated-protocol.mjs",
    "benchmarks/type-aware-corpus-dependencies",
  ]) {
    const target = resolve(root, path);
    mkdirSync(dirname(target), { recursive: true });
    cpSync(resolve(REPO_ROOT, path), target, { recursive: true });
  }
  // A root dependency of the repository that a fixture could import.
  mkdirSync(resolve(root, "node_modules/rolldown"), { recursive: true });
  writeFileSync(resolve(root, "node_modules/rolldown/package.json"), "{}\n");
  writeFileSync(resolve(root, "pnpm-lock.yaml"), "lockfileVersion: '9.0'\n");
  const manifest = JSON.parse(
    readFileSync(resolve(REPO_ROOT, "benchmarks/type-aware-corpus.json")),
  );
  for (const project of manifest.projects.filter(({ id }) => ["svelte", "vue-core"].includes(id))) {
    const fixture = resolve(root, project.fixture);
    mkdirSync(resolve(fixture, "src"), { recursive: true });
    writeFileSync(
      resolve(fixture, "src/service.ts"),
      "export class Service {\n  used() {}\n  unused() {}\n}\n",
    );
    requireSuccess(run("git", ["init", "--quiet", fixture], root));
    requireSuccess(run("git", ["add", "src/service.ts"], fixture));
    requireSuccess(
      run(
        "git",
        [
          "-c",
          "user.name=Corpus Test",
          "-c",
          "user.email=corpus@example.invalid",
          "-c",
          "commit.gpgsign=false",
          "-c",
          "core.hooksPath=/dev/null",
          "commit",
          "--quiet",
          "-m",
          "test: fixture",
        ],
        fixture,
      ),
    );
    project.ref = "HEAD";
  }
  const manifestPath = resolve(root, "manifest.json");
  writeFileSync(manifestPath, JSON.stringify(manifest));
  const binary = resolve(root, "fallow.mjs");
  writeFileSync(
    binary,
    `#!${process.execPath}\nimport { readFileSync } from "node:fs";\nif (process.argv.includes("--version")) console.log("fallow test boundary");\nelse {\n const payload = JSON.parse(readFileSync(new URL("./payload.json", import.meta.url)));\n console.log(JSON.stringify(payload[process.argv.includes("--type-aware") ? "refined" : "baseline"]));\n}\n`,
    { mode: 0o755 },
  );
  const sidecar = resolve(root, "sidecar.mjs");
  writeFileSync(sidecar, "process.exitCode = 99;\n");
  // The script installs the pinned set only when the install stamp differs.
  // A staged home with the stamp of the copied set keeps the test offline.
  const stageHome = (out) => {
    const home = corpusHome(out, homeBase);
    stageCorpusHome({
      home,
      setDirectory: resolve(root, "benchmarks/type-aware-corpus-dependencies"),
      install: (directory) => mkdirSync(resolve(directory, "node_modules")),
    });
  };
  return { root, binary, sidecar, manifestPath, stageHome, homeBase, env };
};

const discoverPayload = (context, project, name, payload) => {
  const { root, binary, sidecar, manifestPath } = context;
  const out = resolve(root, name);
  context.stageHome(out);
  const shared = ["--manifest", manifestPath, "--out-dir", out, "--project", project];
  const script = resolve(root, "scripts/type-aware-corpus.mjs");
  requireSuccess(run(process.execPath, [script, "prepare", ...shared], root, context.env));
  writeFileSync(resolve(root, "payload.json"), JSON.stringify(payload));
  const result = run(
    process.execPath,
    [script, "discover", ...shared, "--fallow-bin", binary, "--sidecar-bin", sidecar],
    root,
    context.env,
  );
  return { result, artifact: resolve(out, "discovery.json") };
};

const discover = (context, project, name, confirmed, promoted) =>
  discoverPayload(context, project, name, {
    baseline: report(confirmed ? ["used"] : []),
    refined: report(promoted ? ["unused"] : [], metadata(confirmed, promoted)),
  });

test(
  "prepared fixtures do not resolve packages from the repository node_modules",
  { skip: process.platform === "win32" },
  (t) => {
    const context = sandbox(t);
    const out = resolve(context.root, "isolated");
    context.stageHome(out);
    const script = resolve(context.root, "scripts/type-aware-corpus.mjs");
    const shared = ["--manifest", context.manifestPath, "--out-dir", out, "--project", "svelte"];
    requireSuccess(
      run(process.execPath, [script, "prepare", ...shared], context.root, context.env),
    );

    const prepared = JSON.parse(readFileSync(resolve(out, "fixtures.json"))).projects[0];
    assert.equal(prepared.dependency_environment.dependency_installation, "pinned-corpus-set");
    assert.equal(
      prepared.dependency_environment.dependency_root,
      "benchmarks/type-aware-corpus-dependencies",
    );
    const fixture = resolve(corpusHome(out, context.homeBase), "fixtures/svelte");
    assert.equal(existsSync(resolve(fixture, "src/service.ts")), true);
    const ancestorsWithModules = [];
    for (let dir = dirname(fixture); dir !== dirname(dir); dir = dirname(dir)) {
      if (existsSync(resolve(dir, "node_modules"))) ancestorsWithModules.push(dir);
    }
    assert.deepEqual(ancestorsWithModules, [corpusHome(out, context.homeBase)]);
  },
);

test(
  "discovery rejects promotions on zero-controls and persists accuracy-core cohorts",
  { skip: process.platform === "win32" },
  (t) => {
    const context = sandbox(t);
    const clean = discover(context, "vue-core", "clean", false, false);
    requireSuccess(clean.result);
    const cleanProject = JSON.parse(readFileSync(clean.artifact)).projects[0];
    assert.equal(cleanProject.baseline_candidate_count, 0);
    assert.equal(cleanProject.refined_candidate_count, 0);
    assert.deepEqual(cleanProject.semantic_only_promotions, []);

    const accuracy = discover(context, "svelte", "accuracy", true, true);
    requireSuccess(accuracy.result);
    const project = JSON.parse(readFileSync(accuracy.artifact)).projects[0];
    assert.equal(project.baseline_candidate_count, 1);
    assert.equal(project.type_aware.candidate_count, 2);
    assert.equal(project.baseline_type_aware.confirmed_used_count, 1);
    assert.equal(project.baseline_type_aware.no_static_references_count, 0);
    assert.deepEqual(
      project.candidates.map(({ member_name }) => member_name),
      ["used"],
    );
    assert.deepEqual(
      project.semantic_only_promotions.map(({ member_name }) => member_name),
      ["unused"],
    );

    const invalid = discover(context, "vue-core", "promoted-control", false, true);
    assert.notEqual(
      invalid.result.status,
      0,
      "a zero-control with a complete promotion must fail discovery",
    );
    assert.match(invalid.result.stderr, /zero-candidate control.*refined/);
    assert.equal(existsSync(invalid.artifact), false);
  },
);

test(
  "discovery rejects a report that does not have the v4 shape",
  { skip: process.platform === "win32" },
  (t) => {
    const context = sandbox(t);
    const v4 = report([]);
    for (const [name, baseline, refined, message] of [
      ["v3", { kind: "dead-code", unused_class_members: [] }, v4, /protocol_version/],
      [
        "rule",
        {
          ...v4,
          summary: { total_findings: 1, by_rule: { "unused-file": 1 } },
          findings: [{ rule: "unused-file", details: {} }],
        },
        v4,
        /unused-file finding, expected only unused-class-member/,
      ],
      ["metadata", v4, v4, /no _meta\.type_aware section/],
    ]) {
      const { result, artifact } = discoverPayload(context, "vue-core", name, {
        baseline,
        refined,
      });
      assert.notEqual(result.status, 0, name);
      assert.match(result.stderr, message);
      assert.equal(existsSync(artifact), false);
    }
  },
);

const measure = (context, project, name) => {
  const { root, binary, sidecar, manifestPath } = context;
  context.stageHome(resolve(root, name));
  const script = resolve(root, "scripts/type-aware-corpus.mjs");
  return run(
    process.execPath,
    [
      script,
      "measure",
      "--manifest",
      manifestPath,
      "--out-dir",
      resolve(root, name),
      "--project",
      project,
      "--fallow-bin",
      binary,
      "--sidecar-bin",
      sidecar,
      "--runs",
      "1",
      "--warmups",
      "1",
    ],
    root,
    context.env,
  );
};

test(
  "measurement accepts a clean zero-control and rejects a refined candidate on it",
  { skip: process.platform === "win32" },
  (t) => {
    const context = sandbox(t);
    requireSuccess(discover(context, "vue-core", "clean", false, false).result);
    requireSuccess(measure(context, "vue-core", "clean"));

    requireSuccess(discover(context, "vue-core", "late-promotion", false, false).result);
    writeFileSync(
      resolve(context.root, "payload.json"),
      JSON.stringify({
        baseline: report([]),
        refined: report(["unused"], metadata(false, true)),
      }),
    );
    const promoted = measure(context, "vue-core", "late-promotion");
    assert.notEqual(promoted.status, 0, "a refined candidate on a zero-control must fail");
    assert.match(promoted.stderr, /zero-candidate control.*refined|unexpected candidates/);
  },
);

test("summary gate rejects a promoted zero-control while allowing accuracy-core promotions", () => {
  const gate = (role, baseline, refined) =>
    summaryChecks({
      zeroControlsClean: zeroControlProjectsClean([
        { role, baseline_candidate_count: baseline, refined_candidate_count: refined },
      ]),
      coverage: {},
      featureBucketValue: {},
      thresholds: {},
      isObject: (value) => value !== null && typeof value === "object",
    }).zero_controls_clean;
  assert.equal(gate("zero-control", 0, 0), true);
  assert.equal(gate("accuracy-core", 1, 1), true);
  assert.equal(gate("zero-control", 0, 1), false);
  assert.equal(gate("zero-control", 1, 0), false);
});
