import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { spawnSync } from "node:child_process";
import { test } from "node:test";
import {
  BACKENDS,
  QUERY_OPERATIONS,
  WIRE_PROTOCOL_VERSION,
} from "../tools/type-aware-sidecar/src/generated-protocol.mjs";
import {
  COMPARED_TOOLS,
  FRAGMENT_DIR,
  changelogFragments,
  fragmentNames,
} from "./changelog-fragments.mjs";
import { releasedSkillNames } from "./released-skills.mjs";

const readJson = (path) => JSON.parse(readFileSync(path, "utf8"));

/** The published release this branch evolves from. */
const RELEASED_TAG = "v4.3.0";

const markdownFilesUnder = (root) =>
  readdirSync(root, { withFileTypes: true }).flatMap((entry) => {
    const path = join(root, entry.name);
    if (entry.isDirectory()) {
      return markdownFilesUnder(path);
    }
    return entry.name.endsWith(".md") ? [path] : [];
  });

const dependabotUpdate = (config, ecosystem, directory) => {
  const update = config
    .split(/(?=^  - package-ecosystem: )/mu)
    .find(
      (candidate) =>
        candidate.includes(`package-ecosystem: ${ecosystem}`) &&
        candidate.split("\n").some((line) => line.trim() === `directory: ${directory}`),
    );
  assert.ok(update, `missing Dependabot update for ${ecosystem} in ${directory}`);
  return update;
};

const documentedFields = (guide, heading) => {
  const marker = `### ${heading}`;
  const start = guide.indexOf(marker);
  assert.notEqual(start, -1, `missing ${heading} section`);

  const remaining = guide.slice(start + marker.length);
  const nextHeading = remaining.indexOf("\n### ");
  const section = nextHeading === -1 ? remaining : remaining.slice(0, nextHeading);

  return [...section.matchAll(/^\|\s*`([^`]+)`\s*\|/gm)].map((match) => match[1]);
};

const markdownSection = (document, heading) => {
  const marker = `## ${heading}`;
  const start = document.indexOf(marker);
  assert.notEqual(start, -1, `missing ${heading} section`);

  const remaining = document.slice(start + marker.length);
  const nextHeading = remaining.indexOf("\n## ");
  return nextHeading === -1 ? remaining : remaining.slice(0, nextHeading);
};

const exportedNodeFunctions = (declarations) => [
  ...new Set(
    [...declarations.matchAll(/^export function ([A-Za-z_$][\w$]*)\(/gmu)].map((match) => match[1]),
  ),
];

const missingDocumentedNodeFunctions = (declarations, readme) => {
  const section = markdownSection(readme, "Editors and integrations");
  return exportedNodeFunctions(declarations).filter(
    (functionName) => !section.includes(`\`${functionName}\``),
  );
};

/** Durations and speedup ratios. Each pattern requires a unit so prose
 * numbers ("0 to 100") are not mistaken for measurements. */
const BENCHMARK_NUMBER_PATTERNS = [/\b\d+(?:\.\d+)?(?:ms|s)\b/gu, /\b\d+(?:\.\d+)?x\b/gu];

const quotedBenchmarkNumbers = (document) => [
  ...new Set(
    BENCHMARK_NUMBER_PATTERNS.flatMap((pattern) =>
      [...document.matchAll(pattern)].map((match) => match[0]),
    ),
  ),
];

test("isolated publishers and the mutation runner receive dependency updates", () => {
  const config = readFileSync(".github/dependabot.yml", "utf8");
  for (const directory of [
    "/.github/publishers/marketplace",
    "/.github/publishers/open-vsx",
    "/tools/mutation-runner",
  ]) {
    const update = dependabotUpdate(config, "npm", directory);
    assert.match(update, /interval: weekly/u, directory);
    assert.match(update, /default-days: 7/u, directory);
  }
});

test("root Dependabot updates skip the typescript that the sidecar pins in lockstep", () => {
  const config = readFileSync(".github/dependabot.yml", "utf8");
  const update = dependabotUpdate(config, "npm", "/");
  const ignoredDependencies = [...update.matchAll(/^\s+- dependency-name: ([^\s]+)$/gmu)].map(
    (match) => match[1],
  );

  assert.ok(ignoredDependencies.includes("typescript"), update);
});

test("fuzz Dependabot updates stay scoped to its registry dependency", () => {
  const config = readFileSync(".github/dependabot.yml", "utf8");
  const update = dependabotUpdate(config, "cargo", "/fuzz");
  const allowedDependencies = [...update.matchAll(/^\s+- dependency-name: ([^\s]+)$/gmu)].map(
    (match) => match[1],
  );

  assert.deepEqual(allowedDependencies, ["libfuzzer-sys"]);
});

/** README prose outside fenced code blocks. Sample output keeps its own numbers. */
const readmeProse = (readme) => readme.replace(/^```[\s\S]*?^```$/gmu, "");

/** Other analysis tools. The README states fallow's own results only. */

const missingBenchmarkNumbers = (readme, benchmarks) =>
  quotedBenchmarkNumbers(readmeProse(readme)).filter((value) => !benchmarks.includes(value));

/** Prose lines that quote a timing and also name another tool. */
const comparisonLines = (readme) =>
  readmeProse(readme)
    .split("\n")
    .filter((line) => quotedBenchmarkNumbers(line).length > 0 && COMPARED_TOOLS.test(line));

/** The fallow version the README names as the vintage of the numbers it quotes. */
const readmeBenchmarkVintage = (readme) =>
  readmeProse(readme).match(/Measured on fallow (\d+\.\d+\.\d+)/u)?.[1];

/** The fallow version in the environment line under Reference Results. */
const benchmarksEnvironmentVersion = (benchmarks) =>
  benchmarks.match(/^Environment:.*?\bfallow (\d+\.\d+\.\d+)/mu)?.[1];

test("README quotes only fallow's own benchmark results", () => {
  const readme = readFileSync("README.md", "utf8");
  const benchmarks = readFileSync("BENCHMARKS.md", "utf8");

  const missing = missingBenchmarkNumbers(readme, benchmarks);
  assert.deepEqual(
    missing,
    [],
    `README quotes numbers absent from BENCHMARKS.md: ${missing.join(", ")}`,
  );
  assert.deepEqual(comparisonLines(readme), [], "README must not compare timings with other tools");
  if (quotedBenchmarkNumbers(readmeProse(readme)).length > 0) {
    assert.equal(
      readmeBenchmarkVintage(readme),
      benchmarksEnvironmentVersion(benchmarks),
      "README benchmark vintage must match the BENCHMARKS.md environment line",
    );
  }

  // Mutation controls: an unknown timing and a comparison are both reported.
  assert.deepEqual(missingBenchmarkNumbers(`${readme}\nfallow takes 9999ms.`, benchmarks), [
    "9999ms",
  ]);
  assert.equal(comparisonLines("fallow takes 74ms, where knip 6 takes 2.01s.\n").length, 1);
  assert.deepEqual(missingBenchmarkNumbers("```\n9999ms\n```\n", benchmarks), []);
});

test("package marketplace metadata does not name other analysis tools", () => {
  // npm, the VS Code Marketplace, and the GitHub Marketplace show these fields as fallow's own pitch.
  const manifests = [
    "npm/fallow/package.json",
    "editors/vscode/package.json",
    "crates/napi/package.json",
  ];
  const offenders = manifests.flatMap((path) => {
    const { description = "", keywords = [] } = JSON.parse(readFileSync(path, "utf8"));
    return [description, ...keywords]
      .filter((value) => COMPARED_TOOLS.test(value))
      .map((value) => `${path}: ${value}`);
  });
  const actionDescription =
    readFileSync("action.yml", "utf8").match(/^description:.*$/mu)?.[0] ?? "";
  if (COMPARED_TOOLS.test(actionDescription)) {
    offenders.push(`action.yml: ${actionDescription}`);
  }

  assert.deepEqual(offenders, []);
  assert.ok(COMPARED_TOOLS.test("knip"), "mutation control: the tool pattern must match");
});

/** The entries under `## [Unreleased]`, which become the next release notes. */
const unreleasedChangelog = (changelog) =>
  changelog.match(/^## \[Unreleased\]\n([\s\S]*?)(?=^## \[)/mu)?.[1] ?? "";

/** The changelog fragments, which become `[Unreleased]` at the release. */
const changelogFragmentText = () =>
  fragmentNames(FRAGMENT_DIR)
    .map((name) => readFileSync(join(FRAGMENT_DIR, name), "utf8"))
    .join("\n");

test("unreleased changelog entries do not name other analysis tools", () => {
  const offenders = [
    unreleasedChangelog(readFileSync("CHANGELOG.md", "utf8")),
    changelogFragmentText(),
  ]
    .join("\n")
    .split("\n")
    .filter((line) => COMPARED_TOOLS.test(line));

  assert.deepEqual(offenders, [], "describe what fallow does, without naming another tool");
  assert.equal(
    unreleasedChangelog("## [Unreleased]\n\n- Matches knip.\n\n## [1.0.0]\n\n- Old knip note.\n"),
    "\n- Matches knip.\n\n",
    "mutation control: only the Unreleased section is checked",
  );
});

test("changelog fragments are valid", () => {
  assert.equal(
    changelogFragments(["check"], process.cwd(), () => {}),
    0,
  );
});

test("root Node API overview follows the published declarations", () => {
  const declarations = readFileSync("crates/napi/types/index.d.ts", "utf8");
  const readme = readFileSync("README.md", "utf8");
  const missing = missingDocumentedNodeFunctions(declarations, readme);

  assert.deepEqual(missing, [], `root Node API overview is missing: ${missing.join(", ")}`);
  assert.match(
    markdownSection(readme, "Editors and integrations"),
    /\[package API reference\]\(crates\/napi\/README\.md\)/u,
  );

  const firstFunction = exportedNodeFunctions(declarations)[0];
  const neuteredReadme = readme.replace(`\`${firstFunction}\``, "`removedFunction`");
  assert.deepEqual(missingDocumentedNodeFunctions(declarations, neuteredReadme), [firstFunction]);
});

test("canonical Fallow skill follows the published Node API", () => {
  const declarations = readFileSync("crates/napi/types/index.d.ts", "utf8");
  const skill = readFileSync(".agents/skills/fallow/SKILL.md", "utf8");
  assert.match(
    skill,
    /references\/node-bindings\.md/u,
    "canonical skill must point at the Node reference",
  );
  const reference = readFileSync(".agents/skills/fallow/references/node-bindings.md", "utf8");
  const missing = exportedNodeFunctions(declarations).filter(
    (functionName) => !reference.includes(`\`${functionName}\``),
  );

  assert.deepEqual(missing, [], `canonical Node reference is missing: ${missing.join(", ")}`);
});

test("Fallow skills preserve exit status and avoid volatile plugin counts", () => {
  const skillEntrypoints = [".agents/skills/fallow/SKILL.md", "npm/fallow/skills/fallow/SKILL.md"];

  for (const path of skillEntrypoints) {
    const skill = readFileSync(path, "utf8");
    assert.doesNotMatch(
      skill,
      /always append `\|\| true`|append `\|\| true` to every/iu,
      `${path} must preserve the Fallow exit status`,
    );
    assert.match(
      skill,
      /do not force a successful status/iu,
      `${path} must reject blanket suppression`,
    );
    assert.doesNotMatch(skill, /2>\/dev\/null/u, `${path} must preserve stderr diagnostics`);
  }

  const skillPaths = [
    ".agents/skills/fallow",
    ".agents/skills/fallow-setup",
    "npm/fallow/skills/fallow",
    "npm/fallow/skills/fallow-setup",
  ].flatMap(markdownFilesUnder);
  // The skill shows the installed hook handler, which hides the stderr of `cd`
  // and not the stderr of Fallow. Rust and JSON escape the command the same way.
  const installedHandler = readFileSync("crates/cli/src/setup_hooks.rs", "utf8").match(
    /^const PROJECT_FALLOW_HANDLER_COMMAND: &str = "(.+)";$/mu,
  )?.[1];
  assert.ok(installedHandler, "setup_hooks.rs must define the installed handler");
  for (const path of skillPaths) {
    const skill = readFileSync(path, "utf8").replaceAll(installedHandler, "");
    assert.doesNotMatch(
      skill,
      /\b\d+\s+(?:(?:auto-detecting|built-in)\s+)?(?:framework\s+)?plugins\b/iu,
      `${path} must resolve the current plugin count from fallow schema`,
    );
    assert.doesNotMatch(skill, /\|\| true/u, `${path} must preserve the Fallow exit status`);
    assert.doesNotMatch(skill, /2>\/dev\/null/u, `${path} must preserve stderr diagnostics`);
  }
});

test("Fallow skills preserve similar-code agent safety rules", () => {
  const skillEntrypoints = [".agents/skills/fallow/SKILL.md", "npm/fallow/skills/fallow/SKILL.md"];

  for (const path of skillEntrypoints) {
    const skill = readFileSync(path, "utf8");
    for (const required of [
      "discovery only",
      "Agents must not authorize setup",
      "Inspect a candidate before judging it",
      "candidate_worthy",
      "behaviorally_equivalent",
      "refactor_safe",
      "--candidates similar-code.json",
      "typed `snapshot`",
      "fails closed on stale source",
      "abstain when evidence is incomplete",
    ]) {
      assert.match(skill, new RegExp(required, "u"), `${path} is missing: ${required}`);
    }
  }

  const releasedSkill = readFileSync("npm/fallow/skills/fallow/SKILL.md", "utf8");
  for (const required of [
    "compare semantically similar functions",
    "similar_code",
    'kind: "inspect"',
    "files:",
    "fallow similar-code review",
    'completion.status: "complete"',
    "needs-human-review",
  ]) {
    assert.match(
      releasedSkill,
      new RegExp(required, "u"),
      `released skill is missing: ${required}`,
    );
  }

  const mcpGuides = [
    ".agents/skills/fallow/SKILL.md",
    ".agents/rules/mcp-server.md",
    "npm/fallow/skills/fallow/SKILL.md",
  ];
  for (const path of mcpGuides) {
    const line = readFileSync(path, "utf8")
      .split("\n")
      .find(
        (candidate) => candidate.includes("similar_code") && candidate.includes('kind: "find"'),
      );
    assert.ok(line, `${path} must document similar_code`);
    assert.match(line, /(?:`files`|files:)/u, `${path} must use the live MCP files parameter`);
    assert.doesNotMatch(
      line,
      /(?:`paths`|paths:)/u,
      `${path} must not advertise the retired MCP paths parameter`,
    );
  }
});

test("released Node reference follows the published declarations", () => {
  const declarations = readFileSync("crates/napi/types/index.d.ts", "utf8");
  const reference = readFileSync("npm/fallow/skills/fallow/references/node-bindings.md", "utf8");
  const missing = exportedNodeFunctions(declarations).filter(
    (functionName) => !reference.includes(`\`${functionName}\``),
  );

  assert.deepEqual(missing, [], `released Node reference is missing: ${missing.join(", ")}`);
  assert.match(reference, /precisely typed `SimilarCodeReport`/u);
});

test("NAPI similar-code declarations and compile fixture stay precise", () => {
  const declarations = readFileSync("crates/napi/types/index.d.ts", "utf8");
  const fixture = readFileSync("crates/napi/tests/types/similar-code.compile.ts", "utf8");
  assert.match(declarations, /SimilarCodeReport = Report<"similar-code">/u);
  const contract = readFileSync("npm/fallow/types/output-contract.d.ts", "utf8");
  assert.match(contract, /embedding_semantics_version: number/u);
  assert.match(contract, /completion: SimilarCodeCompletion/u);
  assert.match(fixture, /generation\.embedding_semantics_version/u);
});

test("similar-code sidecar docs follow the canonical protocol versions", () => {
  const manifest = readJson("crates/similar/similar-code-protocol.json");
  const readme = readFileSync("tools/similar-code-sidecar/README.md", "utf8");

  assert.match(readme, new RegExp(`Wire protocol v${manifest.wire_protocol_version}\\b`, "u"));
  assert.match(
    readme,
    new RegExp(`embedding\\s+semantics v${manifest.embedding_semantics_version}\\b`, "u"),
  );
  assert.match(readme, new RegExp(`"protocol_version": ${manifest.wire_protocol_version}\\b`, "u"));
  assert.match(
    readme,
    new RegExp(`"embedding_semantics_version": ${manifest.embedding_semantics_version}\\b`, "u"),
  );
});

// The sidecar is its own Cargo workspace, so the release profile of the root
// manifest does not apply to it. Without symbol stripping, the Linux provider
// exceeds the release size ceiling of the conformance job.
test("similar-code sidecar strips symbols in its release build", () => {
  const manifest = readFileSync("tools/similar-code-sidecar/Cargo.toml", "utf8");
  const releaseProfile = manifest.match(/^\[profile\.release\]\n((?:(?!^\[).*\n?)*)/mu)?.[1];
  assert.ok(releaseProfile, "the sidecar manifest has a [profile.release] section");
  assert.match(releaseProfile, /^strip = "symbols"$/mu);
});

test("similar-code sidecar links Accelerate only on macOS", () => {
  const manifest = readFileSync("tools/similar-code-sidecar/Cargo.toml", "utf8");
  const sections = new Map();
  let current = null;
  for (const line of manifest.split(/\r?\n/u)) {
    const header = /^\[(.+)\]\s*$/u.exec(line);
    if (header) {
      current = header[1];
      sections.set(current, []);
    } else if (current !== null) {
      sections.get(current).push(line);
    }
  }
  const body = (name) => (sections.get(name) ?? []).join("\n");
  const macos = body(`target.'cfg(target_os = "macos")'.dependencies`);

  // Only candle-core gets the feature: that is the measured configuration.
  assert.match(
    macos,
    /^candle = \{ package = "candle-core", version = "=0\.11\.1", features = \["accelerate"\] \}$/mu,
  );
  assert.doesNotMatch(macos, /candle-nn|candle-transformers/u);
  for (const [name, lines] of sections) {
    if (name === `target.'cfg(target_os = "macos")'.dependencies`) continue;
    assert.doesNotMatch(lines.join("\n"), /accelerate/u, `[${name}] must not enable accelerate`);
  }
});

test("NAPI declarations have one canonical public source", () => {
  const packageJson = readJson("crates/napi/package.json");
  const entry = readFileSync("crates/napi/index.d.ts", "utf8");
  const declarations = readFileSync("crates/napi/types/index.d.ts", "utf8");

  assert.equal(packageJson.types, "index.d.ts");
  assert.ok(packageJson.files.includes("types"));
  assert.equal(entry, 'export * from "./types/index";\n');
  assert.match(declarations, /export interface AnalysisOptions/u);
  assert.match(declarations, /export function analyze/u);
});

test("NAPI package publishes its ES module entry", () => {
  const packageJson = readJson("crates/napi/package.json");

  assert.equal(packageJson.exports["."].import, "./loader.mjs");
  assert.ok(packageJson.files.includes("loader.mjs"));
});

test("NAPI package pins every fallow-owned dependency to its own version", () => {
  const packageJson = readJson("crates/napi/package.json");
  const napiLock = readJson("crates/napi/package-lock.json");
  const owned = (name) => name.startsWith("@fallow-cli/") || name.startsWith("fallow-");

  assert.equal(napiLock.version, packageJson.version, "NAPI lock version");
  for (const [field, deps] of Object.entries({
    "package.json": packageJson.optionalDependencies,
    "package-lock.json root": napiLock.packages[""].optionalDependencies,
  })) {
    const ownedDeps = Object.entries(deps ?? {}).filter(([name]) => owned(name));
    assert.ok(ownedDeps.length > 0, `${field} must list fallow-owned optional dependencies`);
    for (const [name, version] of ownedDeps) {
      assert.equal(version, packageJson.version, `${field} ${name}`);
    }
  }
});

test("published Node packages and Action smoke tests use Node 22", () => {
  const packagePaths = [
    "npm/fallow/package.json",
    "crates/napi/package.json",
    "tools/instrument/package.json",
  ];

  for (const path of packagePaths) {
    assert.equal(readJson(path).engines.node, ">=22", path);
  }

  const napiLock = readJson("crates/napi/package-lock.json");
  assert.equal(napiLock.packages[""].engines.node, ">=22", "NAPI lock root metadata");

  const actionWorkflow = readFileSync(".github/workflows/test-action.yml", "utf8");
  const versions = [...actionWorkflow.matchAll(/^\s+node-version:\s*['"]?(\d+)['"]?\s*$/gm)].map(
    (match) => match[1],
  );
  assert.ok(versions.length > 0, "Action workflow must select a Node runtime");
  assert.deepEqual([...new Set(versions)], ["22"]);
});

test("root repository tooling declares its exact Node floor", () => {
  const rootPackage = readJson("package.json");
  const contributing = readFileSync("CONTRIBUTING.md", "utf8");
  const bootstrap = readFileSync("scripts/bootstrap.mjs", "utf8");

  assert.equal(rootPackage.engines.node, ">=22.13.0");
  assert.match(bootstrap, /^export const MIN_NODE = "22\.13\.0";$/mu);
  assert.match(contributing, /Repository tooling requires Node\.js 22\.13\.0 or later,/);
});

test("type-aware manifest keeps every runtime and package surface in parity", () => {
  const cargo = readFileSync("Cargo.toml", "utf8");
  const workspaceVersion = cargo.match(/^\[workspace\.package\]\nversion = "([^"]+)"/mu)?.[1];
  assert.ok(workspaceVersion, "Cargo.toml must declare workspace.package.version");

  const manifest = readJson("crates/engine/type-aware-protocol.json");
  const sidecarPackage = readJson("tools/type-aware-sidecar/package.json");
  const sidecarLock = readJson("tools/type-aware-sidecar/package-lock.json");
  const generated = readFileSync("tools/type-aware-sidecar/src/generated-protocol.mjs", "utf8");
  const vscodePackager = readFileSync("editors/vscode/scripts/package-type-aware.mjs", "utf8");
  const vscodePackageVerifier = readFileSync(
    "editors/vscode/scripts/verify-packaged-type-aware.mjs",
    "utf8",
  );
  const vscodeTargets = readFileSync("editors/vscode/scripts/vsix-targets.mjs", "utf8");
  const vscodeWorkspace = readFileSync("editors/vscode/pnpm-workspace.yaml", "utf8");
  const vscodePackage = readJson("editors/vscode/package.json");
  const windowsCandidateSmoke = readFileSync(
    "scripts/type-aware-windows-candidate-smoke.mjs",
    "utf8",
  );
  const bundledBackends = [
    "@typescript/typescript-darwin-arm64",
    "@typescript/typescript-darwin-x64",
    "@typescript/typescript-linux-arm64",
    "@typescript/typescript-linux-x64",
    "@typescript/typescript-win32-arm64",
    "@typescript/typescript-win32-x64",
  ];

  assert.equal(manifest.schema_version, 1);
  // scripts/type-aware-protocol-contract.test.mjs ties this version to a hash
  // of the wire contract, so a contract change must raise it.
  assert.ok(
    Number.isInteger(manifest.wire_protocol_version) && manifest.wire_protocol_version >= 8,
  );
  assert.equal(
    JSON.parse(readFileSync("crates/type-aware/type-aware-protocol-contract.json", "utf8"))
      .wire_protocol_version,
    manifest.wire_protocol_version,
  );
  assert.equal(manifest.semantic_schema_version, 3);
  assert.equal(manifest.analysis_operation, "semantic-queries");
  assert.equal(manifest.status_operation, "status");
  assert.equal(manifest.mutant_typecheck_operation, "mutant-typecheck");
  assert.equal(manifest.call_evidence_operation, "call-evidence");
  assert.deepEqual(manifest.query_operations, [
    "symbol-use",
    "symbol-trace",
    "api-surface",
    "symbol-impact",
    "type-coupling",
  ]);
  assert.deepEqual(manifest.session_envelope_types, ["analyze", "shutdown"]);
  assert.equal(manifest.sidecar.package, sidecarPackage.name);
  assert.equal(manifest.sidecar.version_source, "workspace-package");
  assert.equal(sidecarPackage.version, workspaceVersion);
  assert.equal(sidecarLock.version, workspaceVersion);
  assert.equal(sidecarLock.packages[""].version, workspaceVersion);
  const { backend: defaultBackend, experimental_backends: optionalBackends } = manifest;
  assert.equal(defaultBackend.package, "typescript");
  assert.equal(sidecarPackage.dependencies.typescript, defaultBackend.version);
  for (const backend of optionalBackends) {
    // npm excludes prerelease versions such as tsrs `0.20.1-ts7.1.0-beta` from
    // every bounded range, so `*` is the one peer range that accepts any
    // installed tsrs without a warning. The sidecar enforces the real range.
    assert.equal(sidecarPackage.peerDependencies[backend.package], "*");
    assert.equal(sidecarPackage.peerDependenciesMeta[backend.package].optional, true);
    assert.equal(sidecarPackage.devDependencies[backend.package], backend.version);
    assert.equal(sidecarLock.packages[`node_modules/${backend.package}`].version, backend.version);
  }
  assert.equal(vscodePackage.devDependencies.typescript, defaultBackend.version);
  assert.match(vscodePackage.scripts.prepackage, /scripts\/copy-license\.mjs/u);
  assert.match(vscodePackage.scripts["verify:vsix"], /verify-packaged-type-aware\.mjs/u);
  assert.equal(sidecarLock.packages[""].dependencies.typescript, defaultBackend.version);
  assert.equal(sidecarLock.packages["node_modules/typescript"].version, defaultBackend.version);
  assert.deepEqual(sidecarPackage.bin, {
    "fallow-type-aware": "fallow-type-aware.mjs",
  });
  assert.deepEqual(sidecarLock.packages[""].bin, sidecarPackage.bin);
  assert.ok(sidecarPackage.files.includes("fallow-type-aware.mjs"));
  assert.ok(sidecarPackage.files.includes("src"));
  assert.match(generated, /Generated from crates\/engine\/type-aware-protocol\.json/u);
  assert.match(vscodePackager, /cpSync\(join\(sourceRoot, "src"\)/u);
  for (const packageName of bundledBackends) {
    assert.match(vscodeTargets, new RegExp(packageName.replace("/", "\\/"), "u"));
  }
  assert.match(vscodePackageVerifier, /getVsixVariant/u);
  assert.match(vscodeTargets, /tsc(?:\\\\\.exe)?/u);
  assert.match(vscodeTargets, /maxBytes/u);
  assert.match(vscodeWorkspace, /supportedArchitectures:/u);
  assert.match(vscodeWorkspace, /- win32/u);
  assert.match(vscodeWorkspace, /- darwin/u);
  assert.match(vscodeWorkspace, /- linux/u);
  assert.match(windowsCandidateSmoke, /platformPackage\.replace\("@fallow-cli\/", ""\)/u);
  assert.match(windowsCandidateSmoke, /join\(temporaryRoot, platformPack\)/u);
});

test("VS Code public release verification stays exact and credential-free", () => {
  const vscodePackage = readJson("editors/vscode/package.json");
  const verifier = readFileSync("scripts/vscode-public-verify.mjs", "utf8");
  const releaseSecurity = readFileSync("docs/development/release-security.md", "utf8");
  const releaseProcedure = readFileSync("docs/development/release-procedure.md", "utf8");
  for (const cli of ["@vscode/vsce", "ovsx"]) {
    assert.match(vscodePackage.devDependencies[cli], /^\d+\.\d+\.\d+$/u, cli);
  }
  assert.match(verifier, /from "\.\.\/editors\/vscode\/scripts\/vsix-targets\.mjs"/u);
  assert.match(verifier, /VSIX_VARIANTS\.map\(\(\{ target \}\) => target\)/u);
  assert.match(verifier, /marketplace\.visualstudio\.com\/.*extensionquery/u);
  assert.match(verifier, /open-vsx\.org\/api/u);
  assert.match(verifier, /DEFAULT_METADATA_ATTEMPTS = 120/u);
  assert.match(verifier, /DEFAULT_PAYLOAD_ATTEMPTS = 24/u);
  assert.doesNotMatch(verifier, /VSCE_PAT|OVSX_PAT|secrets\./u);
  assert.match(releaseSecurity, /vscode-public-verify/u);
  assert.match(releaseProcedure, /Verify public VS Code registry\s+targets/u);
  assert.match(releaseSecurity, /release-verified.*similar-code-conformance/u);
  assert.match(releaseProcedure, /similar-code-conformance.*release-verified/su);
});

test("type-aware public surfaces expose only the stable protocol", () => {
  const protocol = readFileSync("tools/type-aware-sidecar/src/protocol.mjs", "utf8");
  const cli = readFileSync("tools/type-aware-sidecar/src/cli.mjs", "utf8");
  const guide = readFileSync("docs/type-aware-analysis.md", "utf8");
  const readme = readFileSync("tools/type-aware-sidecar/README.md", "utf8");

  assert.doesNotMatch(protocol, /class-member-uses|operation === "batch"/u);
  assert.doesNotMatch(cli, /class-member-uses|operation === "batch"/u);
  assert.match(guide, /first stable semantic wire contract is version 6/u);
  for (const operation of QUERY_OPERATIONS) {
    assert.ok(
      readme.includes(`\`${operation}\``),
      `README must name the ${operation} query the sidecar accepts`,
    );
  }
  for (const [, version] of readme.matchAll(/\bprotocol\s+v?(\d+)/giu)) {
    assert.equal(
      Number(version),
      WIRE_PROTOCOL_VERSION,
      "README states a protocol version the sidecar no longer accepts",
    );
  }

  for (const surface of [guide, readme, readFileSync("README.md", "utf8")]) {
    assert.doesNotMatch(surface, /proof[- ]of[- ]concept|\bpoc\b/iu);
  }
});

const SIDECAR_ROOT = "tools/type-aware-sidecar";
// These modules select and load the backend package. Every other sidecar
// module must take the TypeScript API from `src/backend.mjs`, so that the
// selected backend and the TypeScript 7.1 path changes apply everywhere.
const BACKEND_LOADERS = new Set([
  "src/backend.mjs",
  "src/backend-preflight.mjs",
  "src/backend-selection.mjs",
]);
const MODULE_SPECIFIER = /\b(?:from|import|require)\s*\(?\s*(["'`])((?:(?!\1)[^\\\n])+)\1/gu;

const directBackendImports = (source) => {
  const packages = BACKENDS.map((backend) => backend.package);
  return [...source.matchAll(MODULE_SPECIFIER)]
    .map((match) => match[2])
    .filter((specifier) =>
      packages.some((name) => specifier === name || specifier.startsWith(`${name}/`)),
    );
};

test("type-aware sidecar imports the TypeScript API only through backend.mjs", () => {
  assert.deepEqual(
    directBackendImports(
      [
        'import { SyntaxKind } from "typescript/unstable/ast";',
        "const ts = await import(`typescript/sync`);",
        'const { version } = require("tsrs/package.json");',
        'import "typescript";',
        'import { sync } from "./backend.mjs";',
        'import ts from "typescript-eslint";',
      ].join("\n"),
    ),
    ["typescript/unstable/ast", "typescript/sync", "tsrs/package.json", "typescript"],
  );

  const violations = [];
  for (const dir of ["src", "test"]) {
    for (const name of readdirSync(join(SIDECAR_ROOT, dir))) {
      const file = `${dir}/${name}`;
      if (!/\.[cm]?js$/u.test(name) || BACKEND_LOADERS.has(file)) continue;
      for (const specifier of directBackendImports(
        readFileSync(join(SIDECAR_ROOT, file), "utf8"),
      )) {
        violations.push(
          `${SIDECAR_ROOT}/${file} imports "${specifier}"; use ./backend.mjs (src/backend.mjs) instead`,
        );
      }
    }
  }
  assert.deepEqual(violations, [], violations.join("\n"));
});

test("CONTRIBUTING uses the root contract generation commands", () => {
  const contributing = readFileSync("CONTRIBUTING.md", "utf8");

  assert.match(contributing, /^npm run generate:contracts$/m);
  assert.match(contributing, /^npm run generate:contracts:check$/m);
});

test("plugin authoring guide documents every top-level schema field", () => {
  const guide = readFileSync("docs/plugin-authoring.md", "utf8");
  const schema = readJson("plugin-schema.json");
  const documented = [
    ...documentedFields(guide, "Required"),
    ...documentedFields(guide, "Optional"),
  ].toSorted();
  const schemaFields = Object.keys(schema.properties).toSorted();

  assert.deepEqual(documented, schemaFields);
});

test("FALLOW_FORMAT docs include every GitHub-native format", () => {
  const formatSource = readFileSync("crates/cli/src/cli_format.rs", "utf8");
  const githubFormats = [...formatSource.matchAll(/#\[value\(name = "(github-[^"]+)"\)\]/g)].map(
    (match) => match[1],
  );
  assert.ok(githubFormats.length > 0, "Rust format catalog must include GitHub-native formats");

  const docs = readFileSync("docs/environment-variables.md", "utf8");
  const row = docs.match(/^\| `FALLOW_FORMAT` \| ([^|]+)\|/m);
  assert.ok(row, "environment variable docs must contain a FALLOW_FORMAT row");
  const documentedFormats = new Set([...row[1].matchAll(/`([^`]+)`/g)].map((match) => match[1]));

  for (const format of githubFormats) {
    assert.ok(documentedFormats.has(format), `FALLOW_FORMAT docs are missing ${format}`);
  }
});

test("the analysis clock env var is documented where users look for it", () => {
  const clock = readFileSync("crates/engine/src/clock.rs", "utf8");
  const name = clock.match(/pub\(crate\) const CLOCK_EPOCH_ENV: &str = "([^"]+)";/u);
  assert.ok(name, "clock.rs must declare the reference-epoch environment variable");

  const docs = readFileSync("docs/environment-variables.md", "utf8");
  const row = new RegExp(`^\\| \`${name[1]}\` \\|`, "mu");
  assert.match(docs, row, `environment variable docs are missing a ${name[1]} row`);
  assert.doesNotMatch(
    docs.slice(docs.indexOf("## Internal markers")),
    new RegExp(name[1], "u"),
    `${name[1]} is a user knob, not an internal marker`,
  );
});

test("comment quality guard runs for commits, Claude edits, and CI", () => {
  const preCommit = readFileSync("hk.pkl", "utf8");
  const claudeSettings = readFileSync(".claude/settings.json", "utf8");
  const ci = readFileSync(".github/workflows/ci.yml", "utf8");

  assert.match(preCommit, /check-comment-quality\.mjs --staged/u);
  assert.match(claudeSettings, /check-comment-quality\.mjs.*--working-tree.*--claude-hook/u);
  assert.match(claudeSettings, /"matcher": "Edit\|Write\|MultiEdit"/u);
  assert.match(claudeSettings, /check-comment-quality\.mjs\\" --claude-pre-tool/u);
  assert.match(ci, /node scripts\/check-comment-quality\.mjs --all/u);
});

test("the API facade boundary also covers scripts, manifests and documentation", () => {
  // cargo-fallow checks Rust sources. Apply the same rule to all tracked text.
  const rule = readFileSync("Cargo.toml", "utf8")
    .split("[[workspace.metadata.fallow.boundaries.sources]]")
    .find((section) => section.trimStart().startsWith('rule = "no-api-facade"'));
  assert.ok(rule, "missing no-api-facade rule");
  const paths = JSON.parse(rule.match(/^paths = (.+)$/mu)[1]);
  const deny = JSON.parse(rule.match(/^deny = (.+)$/mu)[1]);
  // Match bare names as well as imports and paths. A longer identifier is a different name.
  const names = deny.map((name) => name.replace(/(?:::|\/)$/u, ""));
  const patterns = names.flatMap((name) => ["-e", name]);
  const matches = spawnSync("git", ["grep", "-I", "-F", "-w", "-o", ...patterns, "--", ...paths], {
    encoding: "utf8",
  });
  assert.equal(matches.status, 0, matches.stderr);
  const [moduleName, packageName, sourceRoot] = names;
  const allowed = [
    // Four dated entries record the Rust imports that shipped in those releases.
    ...Array(4).fill(`docs/backwards-compatibility.md:${moduleName}`),
    // The oracles need all three names to run tests in historical checkouts.
    ...[moduleName, packageName, sourceRoot].map(
      (name) => `scripts/oracle-proof/legacy-api.mjs:${name}`,
    ),
    // The version check reads a moved constant at its old place on `main`.
    `scripts/check-version-bumps.mjs:${sourceRoot}`,
    // Hash method 2 includes the original source root in the protocol pin.
    `scripts/type-aware-protocol-contract.mjs:${sourceRoot}`,
  ];
  assert.deepEqual(matches.stdout.trim().split(/\r?\n/u).toSorted(), allowed.toSorted());
});

test("Miri cfg guard runs for pushes and on every pull request", () => {
  const hooks = readFileSync("hk.pkl", "utf8");
  const command = readFileSync("scripts/hook-cargo-fallow.sh", "utf8");
  const ci = readFileSync(".github/workflows/ci.yml", "utf8");
  const manifest = readFileSync("Cargo.toml", "utf8");
  const job = /\n  cargo-fallow:\n[\s\S]*?(?=\n  [\w-]+:\n)/u.exec(ci)?.[0] ?? "";

  // `cargo fallow check` runs the boundary rules, unless the command selects
  // other checks.
  const prePush = /\["pre-push"\][\s\S]*$/u.exec(hooks)?.[0] ?? "";
  assert.match(prePush, /sh scripts\/hook-cargo-fallow\.sh origin\/main upstream\/main/u);
  const checks = command.match(/exec cargo fallow check .*/gu) ?? [];
  assert.equal(checks.length, 2);
  for (const check of checks) {
    assert.match(check, /--fail-on-issues/u);
    assert.doesNotMatch(check, /--(?:only|skip)\b/u);
  }
  // Without a `command` input, the action runs `cargo fallow check`.
  assert.match(job, /uses: fallow-rs\/cargo-fallow@/u);
  assert.doesNotMatch(job, /^\s+(?:command|args|fail-on-issues):/mu);
  // A finding in the baseline does not fail the check. Only the complexity
  // check can have accepted findings, so no boundary violation can hide.
  const baseline = readJson("cargo-fallow-baseline.json");
  assert.deepEqual([...new Set(baseline.findings.map(({ check }) => check))], ["complexity"]);
  assert.match(
    manifest,
    /rule = "miri-build-compiles"\nbuilds = \[\["test"\], \["test", "miri"\]\]/u,
  );
  // The Miri job is path-filtered, so the cfg rule must run in a job with no
  // path filter.
  assert.doesNotMatch(job.split("steps:")[0], /^\s+if:/mu);
});

test("file-size guard runs for commits and on every pull request", () => {
  const preCommit = readFileSync("hk.pkl", "utf8");
  const ci = readFileSync(".github/workflows/ci.yml", "utf8");
  const job = /\n  cargo-fallow:\n[\s\S]*?(?=\n  [\w-]+:\n)/u.exec(ci)?.[0] ?? "";

  assert.match(preCommit, /staged\("scripts\/hook-file-size\.mjs"/u);
  assert.match(preCommit, /cargo fallow size --staged --fail-on-growth/u);
  // A path filter on the job would let a pull request skip the step.
  assert.doesNotMatch(job.split("steps:")[0], /^\s+if:/mu);
  // `base: auto` gives the check step the merge base, so `check` enforces
  // the file-growth gate.
  assert.match(job, /baseline: cargo-fallow-baseline\.json\n\s+base: auto/u);
  // A rebase commits resolved conflicts without the pre-commit hook. So the
  // pre-push check must also enforce the file-growth gate against the base.
  const prePush = /\["pre-push"\][\s\S]*$/u.exec(preCommit)?.[0] ?? "";
  assert.match(prePush, /sh scripts\/hook-cargo-fallow\.sh origin\/main upstream\/main/u);
});

test("fallow audit holds the file-length rule for .mjs and .ts files", () => {
  const hooks = readFileSync("hk.pkl", "utf8");
  const ci = readFileSync(".github/workflows/ci.yml", "utf8");
  const config = readJson(".fallowrc.json");
  const gate = readJson("scripts/fallow-file-length.json");
  const selfAnalyze = /\n  fallow-self-analyze:\n[\s\S]*?(?=\n  [\w-]+:\n)/u.exec(ci)?.[0] ?? "";
  const filter = /\n {12}self-analyze:\n((?: {14}- .*\n)+)/u.exec(ci)?.[1] ?? "";

  // The overrides live in the gate config only. In .fallowrc.json they would
  // change each `fallow health` run in the repository, also the snapshot
  // tests of fixtures that read the root config.
  assert.equal(config.health?.thresholdOverrides, undefined);
  const [limit] = gate.health.thresholdOverrides;
  assert.deepEqual(limit.files, ["**/*.mjs", "**/*.ts"]);
  assert.equal(limit.maxFileLines, 2000);
  assert.equal(gate.extends, "../.fallowrc.json");
  assert.equal(gate.audit.worsened, "error");

  const preCommit = /\["pre-commit"\][\s\S]*?(?=\n  \["commit-msg"\])/u.exec(hooks)?.[0] ?? "";
  const prePush = /\["pre-push"\][\s\S]*$/u.exec(hooks)?.[0] ?? "";
  assert.match(preCommit, /sh scripts\/hook-file-length\.sh HEAD/u);
  assert.match(prePush, /sh scripts\/hook-file-length\.sh origin\/main upstream\/main/u);

  // The job has a path filter, so the filter must hold each file type that
  // the rule checks and the two config files.
  for (const pattern of [
    "'**/*.mjs'",
    "'**/*.ts'",
    "'.fallowrc.json'",
    "'scripts/fallow-file-length.json'",
  ]) {
    assert.ok(filter.includes(pattern), `self-analyze filter misses ${pattern}`);
  }
  assert.match(
    selfAnalyze,
    /audit --config scripts\/fallow-file-length\.json --base HEAD\^1 --no-css/u,
  );
  // A partial clone with full history makes the git churn of
  // `health --targets` fetch blobs one at a time.
  assert.match(selfAnalyze, /fetch-depth: 2/u);
  assert.doesNotMatch(selfAnalyze, /filter: blob:none/u);
});

/**
 * The envelope named `name` and every envelope embedding it, mapped to the numeric
 * `schema_version` it publishes. An envelope is a definition whose
 * `schema_version` property carries a `const` (or an `enum` of the closed
 * numeric set a shared CLI/programmatic shape uses). The walk does not go
 * past an envelope in `stopAt`: an envelope that embeds it is reached only
 * through other paths.
 */
const envelopesEmbedding = (definitions, name, stopAt = new Set()) => {
  const parents = new Map();
  const collect = (node, owner) => {
    if (Array.isArray(node)) {
      for (const item of node) collect(item, owner);
      return;
    }
    if (!node || typeof node !== "object") return;
    const ref = node.$ref;
    if (typeof ref === "string" && ref.startsWith("#/definitions/")) {
      const child = ref.slice("#/definitions/".length);
      if (!parents.has(child)) parents.set(child, new Set());
      parents.get(child).add(owner);
    }
    for (const value of Object.values(node)) collect(value, owner);
  };
  for (const [owner, schema] of Object.entries(definitions)) collect(schema, owner);

  const reached = new Set([name]);
  const stack = [name];
  while (stack.length > 0) {
    const node = stack.pop();
    if (node !== name && stopAt.has(node)) continue;
    for (const parent of parents.get(node) ?? []) {
      if (!reached.has(parent)) {
        reached.add(parent);
        stack.push(parent);
      }
    }
  }

  const versions = new Map();
  for (const owner of reached) {
    const property = definitions[owner]?.properties?.schema_version;
    if (!property) continue;
    const target = property.$ref
      ? (definitions[property.$ref.slice("#/definitions/".length)] ?? {})
      : property;
    const version = target.const ?? target.enum;
    if (version !== undefined) versions.set(owner, JSON.stringify(version));
  }
  return versions;
};

/**
 * Each envelope that keeps its `schema_version` while a contract that it
 * embeds dropped a required field. An embedded envelope that bumped its own
 * version carries the change: docs/backwards-compatibility.md (#5767) keeps
 * the root version of audit and combined for a section change.
 */
const droppedRequiredBreaks = (before, after) => {
  const breaks = [];
  for (const [name, schema] of Object.entries(before)) {
    if (!(name in after)) continue;
    const lost = (schema.required ?? []).filter(
      (field) => !(after[name].required ?? []).includes(field),
    );
    if (lost.length === 0) continue;

    const oldVersions = envelopesEmbedding(before, name);
    const bumped = new Set(
      [...envelopesEmbedding(after, name)]
        .filter(([envelope, version]) => oldVersions.get(envelope) !== version)
        .map(([envelope]) => envelope),
    );
    for (const [envelope, version] of envelopesEmbedding(after, name, bumped)) {
      if (oldVersions.get(envelope) === version) {
        breaks.push(
          `${envelope} still publishes schema_version ${version} while ${name} dropped required ${lost.join(", ")}`,
        );
      }
    }
  }
  return breaks;
};

test("schema policy stops at an embedded envelope that bumped its own version", () => {
  // docs/backwards-compatibility.md (#5767): an audit or combined section
  // carries its own schema_version, so a change inside the section bumps
  // the section and not the root.
  const definitions = (sectionVersion, required) => ({
    Root: {
      properties: { schema_version: { const: 5 }, section: { $ref: "#/definitions/Section" } },
    },
    Section: {
      properties: {
        schema_version: { const: sectionVersion },
        body: { $ref: "#/definitions/Body" },
      },
    },
    Body: { required },
  });
  const before = definitions(1, ["count"]);
  const bumped = definitions(2, []);
  const frozen = definitions(1, []);
  assert.deepEqual(droppedRequiredBreaks(before, bumped), []);
  assert.deepEqual(droppedRequiredBreaks(before, frozen), [
    "Section still publishes schema_version 1 while Body dropped required count",
    "Root still publishes schema_version 5 while Body dropped required count",
  ]);
});

test("schema policy includes a standalone envelope when its own fields change", () => {
  const definitions = {
    Report: { properties: { schema_version: { const: 1 } }, required: ["result"] },
  };
  const before = envelopesEmbedding(definitions, "Report");
  const after = envelopesEmbedding({ Report: { ...definitions.Report, required: [] } }, "Report");
  assert.equal(before.get("Report"), "1");
  assert.equal(after.get("Report"), before.get("Report"));
});

test("a required output field cannot be dropped at a frozen schema_version", (t) => {
  const previous = spawnSync("git", ["show", `${RELEASED_TAG}:docs/output-schema.json`], {
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
  });
  if (previous.status !== 0) {
    // A clone without the released tag cannot answer this. Report it as
    // skipped rather than passing: a green line here would say the schema was
    // compared when nothing was.
    t.skip(`${RELEASED_TAG} is not in this clone, so the schema baseline is unreachable`);
    return;
  }

  const before = JSON.parse(previous.stdout).definitions;
  const after = readJson("docs/output-schema.json").definitions;
  const breaks = droppedRequiredBreaks(before, after);

  assert.deepEqual(
    breaks,
    [],
    `docs/backwards-compatibility.md requires a bump when an existing wire field is removed, ` +
      `and every envelope that embeds the changed contract bumps with it:\n  ${breaks.join("\n  ")}`,
  );
});

/**
 * The compatibility entry and the changelog both count the dead-code arrays that
 * may carry `reachability_caveats[]`. The count drifted once already: a commit
 * added the ninth array and updated only the compatibility doc, leaving the
 * changelog telling readers that eight carry it and that the ninth stays out.
 * The newest changelog statement must match: an unreleased fragment in
 * `changelog.d/` comes before `CHANGELOG.md`, so a released entry keeps the
 * count of its own release.
 */
/** The unreleased changelog fragments, sorted by name, then `CHANGELOG.md`. */
const newestChangelogText = () =>
  [
    ...readdirSync("changelog.d")
      .filter((name) => name.endsWith(".md"))
      .toSorted()
      .map((name) => readFileSync(join("changelog.d", name), "utf8")),
    readFileSync("CHANGELOG.md", "utf8"),
  ].join("\n");

test("the caveat array count in the docs matches the findings that carry one", () => {
  const findings = readFileSync("crates/types/src/output_dead_code.rs", "utf8");
  const carriers = [...findings.matchAll(/pub reachability_caveats: Vec<ReachabilityCaveat>,/gu)]
    .length;
  assert.ok(carriers > 0, "output_dead_code.rs must declare caveat-carrying findings");

  const numberWords = new Map([
    ["seven", 7],
    ["eight", 8],
    ["nine", 9],
    ["ten", 10],
    ["eleven", 11],
    ["twelve", 12],
  ]);
  const counted = (source, pattern, label) => {
    const match = source.match(pattern);
    assert.ok(match, `${label} must state how many arrays can carry the caveat`);
    const spelled = numberWords.get(match[1].toLowerCase());
    assert.ok(spelled, `${label} spells an unrecognized count: ${match[1]}`);
    return spelled;
  };

  assert.equal(
    counted(
      readFileSync("docs/backwards-compatibility.md", "utf8"),
      /carry `reachability_caveats\[\]`\*\*: (\w+) arrays/u,
      "docs/backwards-compatibility.md",
    ),
    carriers,
  );
  assert.equal(
    counted(newestChangelogText(), /(\w+) arrays carry it:/u, "the newest changelog entry"),
    carriers,
  );
});

/** Every file of a released skill tree, relative to the tree, sorted. */
const releasedSkillFiles = (name) => {
  const root = join("npm/fallow/skills", name);
  const walk = (dir) =>
    readdirSync(join(root, dir), { withFileTypes: true }).flatMap((entry) => {
      const path = dir ? `${dir}/${entry.name}` : entry.name;
      return entry.isDirectory() ? walk(path) : [path];
    });
  return walk("").toSorted();
};

test("released skills agree across the npm package, the fallow-output embed, and agent install", () => {
  const released = releasedSkillNames(".");
  assert.deepEqual(released, ["fallow", "fallow-setup"]);

  const buildScript = readFileSync("crates/output/build/embed_skills.rs", "utf8");
  const embedded = [
    ...buildScript.matchAll(
      /^ {8}"([a-z-]+)",\n {8}&\[\n([\s\S]*?)^ {8}\],\n(?: {8}\/\/.*\n)* {8}&\[([^\]]*)\],/gmu,
    ),
  ];
  assert.deepEqual(
    embedded.map(([, name]) => name),
    released,
    "crates/output/build/embed_skills.rs must embed every released skill in the same order",
  );
  for (const [, name, list, dirs] of embedded) {
    const listed = [...list.matchAll(/"([^"]+)"/gu)].map(([, path]) => path);
    const fromDirs = [...dirs.matchAll(/"([^"]+)"/gu)].flatMap(([, dir]) =>
      readdirSync(join("npm/fallow/skills", name, dir))
        .filter((file) => file.endsWith(".md"))
        .map((file) => `${dir}/${file}`),
    );
    const files = [...listed, ...fromDirs].toSorted();
    assert.deepEqual(files, releasedSkillFiles(name), `embed_skills.rs file list for ${name}`);
  }

  const install = readFileSync("crates/cli/src/agent_install/skill.rs", "utf8");
  const installed = [...install.matchAll(/^ {8}name: "([a-z-]+)",$/gmu)].map(([, name]) => name);
  assert.deepEqual(installed, released, "RELEASED_SKILLS in agent_install/skill.rs");
});

test("fallow-setup skill keeps its trigger and the responsibility split", () => {
  const skill = readFileSync("npm/fallow/skills/fallow-setup/SKILL.md", "utf8");
  const description = skill.match(/^description: (.+)$/mu)?.[1] ?? "";
  assert.equal(
    description,
    "Set up or modernize code-quality tooling for JavaScript and TypeScript projects. Use when creating a project, adding code-health or CI quality checks, making a repository agent-ready, or consolidating dead-code, duplication, architecture, dependency, and changed-code analysis. Do not use for formatting-only, lint-rule-only, or TypeScript type-error tasks. Do not use to run an analysis of a project that is already set up; use the fallow skill for that.",
  );
  // Claude Code caps the description plus `when_to_use` at 1,536 characters.
  assert.ok(description.length <= 1536, `description has ${description.length} characters`);
  assert.ok(skill.split("\n").length < 500, "SKILL.md must stay short; detail goes to references");
  for (const required of [
    "fallow setup recommend --format json --quiet",
    "fallow setup agent install --dry-run",
    "Oxfmt",
    "Oxlint",
    "tsc --noEmit",
    "parity check",
  ]) {
    assert.ok(skill.includes(required), `fallow-setup SKILL.md is missing: ${required}`);
  }
});

test("the fallow crate is published in lockstep with fallow-cli", () => {
  const workspace = readFileSync("Cargo.toml", "utf8");
  const version = /^\[workspace\.package\]\nversion = "([^"]+)"/mu.exec(workspace)?.[1];
  assert.ok(version, "the workspace has a version");
  const manifest = readFileSync("packaging/crates-io/fallow/Cargo.toml", "utf8");
  // An installed version blocks a second `cargo install`, so the wrapper must move
  // with each release and pin the matching fallow-cli.
  assert.match(manifest, new RegExp(`^name = "fallow"\\nversion = "${version}"$`, "mu"));
  assert.match(manifest, new RegExp(`^fallow-cli = "=${version}"$`, "mu"));
  // `libmimalloc-sys` declares `links = "mimalloc"`, so Cargo refuses two versions
  // in one graph. A different requirement here makes the release publish fail.
  const allocator = /^mimalloc = .+$/mu;
  assert.equal(manifest.match(allocator)?.[0], workspace.match(allocator)?.[0]);

  const release = readFileSync(".github/workflows/release.yml", "utf8");
  const cli = release.indexOf("fallow-cli fallow-mcp; do");
  const wrapper = release.indexOf("--manifest-path packaging/crates-io/fallow/Cargo.toml");
  assert.ok(cli > 0, "the release publishes fallow-cli");
  assert.ok(wrapper > cli, "the release publishes the fallow crate after fallow-cli");

  const sync = readFileSync("scripts/sync-npm-versions.sh", "utf8");
  assert.match(sync, /packaging\/crates-io\/fallow\/Cargo\.toml/u);
});

test("the extension pnpm project enforces the 7-day minimum release age", () => {
  // pnpm 11 ignores pnpm keys in `.npmrc`, so the age limit must be in
  // `pnpm-workspace.yaml` of the extension.
  const settings = readFileSync("editors/vscode/pnpm-workspace.yaml", "utf8");
  assert.match(settings, /^minimumReleaseAge: 10080$/mu);
});

test("no tracked .npmrc holds the pnpm minimum-release-age key", () => {
  // pnpm 11 ignores pnpm keys in `.npmrc`. A key there gives a false sense
  // of protection, so the age limit belongs in `pnpm-workspace.yaml`.
  const listed = spawnSync("git", ["ls-files", "*.npmrc", ".npmrc"], { encoding: "utf8" });
  assert.equal(listed.status, 0, listed.stderr);
  const files = listed.stdout.split("\n").filter(Boolean);
  assert.ok(files.includes("editors/vscode/.npmrc"));
  for (const file of files) {
    const npmrc = readFileSync(file, "utf8");
    assert.doesNotMatch(npmrc, /^minimum-release-age=/mu, `${file}: pnpm 11 ignores this key`);
  }
});

test("fallow skill routes feedback requests to fallow feedback", () => {
  const skill = readFileSync("npm/fallow/skills/fallow/SKILL.md", "utf8");
  const description = skill.match(/^description: (.+)$/mu)?.[1] ?? "";
  const whenToUse = skill.match(/^## When to Use\n([\s\S]*?)\n## /mu)?.[1] ?? "";
  assert.ok(description.length <= 1536, `description has ${description.length} characters`);
  assert.ok(skill.split("\n").length < 500, "SKILL.md must stay short; detail goes to references");
  assert.match(description, /\bfallow feedback\b/u, "description must route to fallow feedback");
  assert.match(whenToUse, /`fallow feedback`/u, "When to Use must name `fallow feedback`");
  const rule = skill.match(/^17\. \*\*Preview `fallow feedback`.*$/mu)?.[0] ?? "";
  for (const required of [
    "--type <kind>",
    "`feature`",
    "only after the user approves",
    "--yes --confirm <digest>",
    "`submit: true`",
    "`new_issue_url`",
  ]) {
    assert.ok(rule.includes(required), `feedback rule 17 is missing: ${required}`);
  }
});

test("fallow skill includes pre-edit graph orientation and anti-split-gaming rules", () => {
  const skill = readFileSync("npm/fallow/skills/fallow/SKILL.md", "utf8");
  const orientationRule =
    skill.match(
      /^18\. \*\*Check coupling and boundaries before you edit shared modules\*\*.*$/mu,
    )?.[0] ?? "";
  for (const required of [
    "`fallow guard <files>`",
    "`fallow trace <file>:<symbol>`",
    "`fallow trace --path <from> <to>`",
    "`fallow dead-code --type-aware --symbol-impact <file>:<export>`",
    "`fallow audit`",
    "end-of-change check",
  ]) {
    assert.ok(
      orientationRule.includes(required),
      `pre-edit orientation rule 18 is missing: ${required}`,
    );
  }

  const complexityRule =
    skill.match(/^19\. \*\*Simplify control flow to resolve complexity findings\*\*.*$/mu)?.[0] ??
    "";
  for (const required of [
    "`fallow audit`",
    "`fallow health`",
    "single-use helpers",
    "`cleared_complexity.functions[].expanded_cognitive`",
  ]) {
    assert.ok(complexityRule.includes(required), `complexity rule 19 is missing: ${required}`);
  }
});

const INTEGRATION_HUB_CRATES = ["cli", "type-aware", "mcp", "engine", "multicall"];
const STANDALONE_INTEGRATION_ALLOWLIST = new Set([
  "crates/engine/tests/finding_id_filter.rs",
  "crates/type-aware/tests/mutation_corpus.rs",
  "crates/cli/tests/drift/main.rs",
]);

const featureGatedTestPaths = (manifestText) => {
  const paths = new Set();
  for (const block of manifestText.split(/^\[\[test\]\]\r?$/mu).slice(1)) {
    const body = block.split(/^\[/mu)[0];
    const featuresMatch = /^\s*required-features\s*=\s*\[([^\]]*)\]/mu.exec(body);
    if (!featuresMatch || !/["'][^"']+["']/u.test(featuresMatch[1])) continue;
    const pathMatch = /^\s*path\s*=\s*["']([^"']+)["']/mu.exec(body);
    if (pathMatch) {
      paths.add(pathMatch[1]);
      continue;
    }
    const nameMatch = /^\s*name\s*=\s*["']([^"']+)["']/mu.exec(body);
    if (nameMatch) {
      paths.add(`tests/${nameMatch[1]}.rs`);
      paths.add(`tests/${nameMatch[1]}/main.rs`);
    }
  }
  return paths;
};

const discoveredIntegrationBinaries = (crateDir, entries) => {
  const binaries = [];
  for (const entry of entries) {
    if (entry.isFile && entry.name.endsWith(".rs")) {
      binaries.push({
        relativeToCrate: `tests/${entry.name}`,
        repoPath: `crates/${crateDir}/tests/${entry.name}`,
      });
    } else if (entry.isDirectory && entry.name !== "integration" && entry.hasMainRs) {
      binaries.push({
        relativeToCrate: `tests/${entry.name}/main.rs`,
        repoPath: `crates/${crateDir}/tests/${entry.name}/main.rs`,
      });
    }
  }
  return binaries;
};

const unexpectedStandaloneIntegrationTests = (crateDir, entries, manifestText) => {
  const featureGated = featureGatedTestPaths(manifestText);
  return discoveredIntegrationBinaries(crateDir, entries)
    .filter(
      ({ relativeToCrate, repoPath }) =>
        !featureGated.has(relativeToCrate) && !STANDALONE_INTEGRATION_ALLOWLIST.has(repoPath),
    )
    .map(({ repoPath }) => repoPath);
};

test("integration-hub crates keep new suites inside tests/integration/main.rs", () => {
  const unexpected = [];
  const seenAllowlisted = new Set();

  for (const crateDir of INTEGRATION_HUB_CRATES) {
    const testsDir = join("crates", crateDir, "tests");
    const entries = readdirSync(testsDir, { withFileTypes: true }).map((entry) => ({
      name: entry.name,
      isFile: entry.isFile(),
      isDirectory: entry.isDirectory(),
      hasMainRs: entry.isDirectory() && readdirSync(join(testsDir, entry.name)).includes("main.rs"),
    }));
    const manifestText = readFileSync(join("crates", crateDir, "Cargo.toml"), "utf8");
    for (const { repoPath } of discoveredIntegrationBinaries(crateDir, entries)) {
      if (STANDALONE_INTEGRATION_ALLOWLIST.has(repoPath)) {
        seenAllowlisted.add(repoPath);
      }
    }
    unexpected.push(...unexpectedStandaloneIntegrationTests(crateDir, entries, manifestText));
  }

  assert.deepEqual(
    unexpected,
    [],
    `add new integration suites as modules in tests/integration/main.rs instead of standalone binaries: ${unexpected.join(", ")}`,
  );
  assert.deepEqual(
    [...seenAllowlisted].toSorted(),
    [...STANDALONE_INTEGRATION_ALLOWLIST].toSorted(),
    "remove deleted files from STANDALONE_INTEGRATION_ALLOWLIST",
  );

  // Mutation controls: unapproved .rs files, subdirectory main.rs binaries, and empty
  // required-features all fail; non-empty feature-gated name-only and explicit paths pass.
  assert.deepEqual(
    unexpectedStandaloneIntegrationTests(
      "cli",
      [
        { name: "stray_suite.rs", isFile: true, isDirectory: false, hasMainRs: false },
        { name: "new_dir", isFile: false, isDirectory: true, hasMainRs: true },
        { name: "integration", isFile: false, isDirectory: true, hasMainRs: true },
      ],
      "",
    ),
    ["crates/cli/tests/stray_suite.rs", "crates/cli/tests/new_dir/main.rs"],
  );
  assert.deepEqual(
    unexpectedStandaloneIntegrationTests(
      "cli",
      [{ name: "empty_gate.rs", isFile: true, isDirectory: false, hasMainRs: false }],
      '[[test]]\nname = "empty_gate"\npath = "tests/empty_gate.rs"\nrequired-features = []\n',
    ),
    ["crates/cli/tests/empty_gate.rs"],
  );
  assert.deepEqual(
    unexpectedStandaloneIntegrationTests(
      "cli",
      [
        { name: "gated_suite.rs", isFile: true, isDirectory: false, hasMainRs: false },
        { name: "inferred_suite.rs", isFile: true, isDirectory: false, hasMainRs: false },
      ],
      '[[test]]\r\nname = "gated_suite"\r\npath = \'tests/gated_suite.rs\'\r\nrequired-features = ["test-sidecar-key"]\r\n\r\n[[test]]\r\nname = "inferred_suite"\r\nrequired-features = ["test-sidecar-key"]\r\n',
    ),
    [],
  );
});

test("Grok Build uses the current product name across the workspace", () => {
  const legacy = "Cursor";
  const result = spawnSync(
    "git",
    ["grep", "-Inw", legacy, "--", ".", ":!CHANGELOG.md", ":!**/CHANGELOG.md", ":!changelog.d/**"],
    {
      encoding: "utf8",
    },
  );
  assert.ok(result.status === 0 || result.status === 1, result.stderr);
  const violations = result.stdout.split("\n").filter((line) => {
    if (line.startsWith("scripts/repository-policy.test.mjs:")) return false;
    const text = line
      .replaceAll(`formerly ${legacy}`, "")
      .replaceAll(`${legacy} is now Grok Build. Use 'grok'.`, "")
      .replaceAll(`Fallow: Inspect Symbol at ${legacy}`, "")
      .replaceAll(`${legacy} past the last fully-consumed root template body`, "")
      .replaceAll(/\b(?:std::io::|syn::buffer::)Cursor\b|\bCursor(?=::new\(|<'| \{)/gu, "")
      .replaceAll(/use std::io::\{(?:BufReader, Cursor|Cursor, Write)\}/gu, "");
    return new RegExp(`\\b${legacy}\\b`, "u").test(text);
  });
  assert.deepEqual(violations, []);
});

test("Docker build context, base toolchain pin, and Dependabot stay aligned", () => {
  const toolchain = readFileSync("rust-toolchain.toml", "utf8");
  const channel = toolchain.match(/^channel\s*=\s*"([^"]+)"/mu)?.[1];
  assert.ok(channel, "rust-toolchain.toml must pin a channel");

  const dockerfileDev = readFileSync("Dockerfile.dev", "utf8");
  const rustBaseMatch = dockerfileDev.match(
    /^FROM rust:([^-\s]+)-bookworm@sha256:[0-9a-f]{64} AS builder$/mu,
  );
  assert.ok(rustBaseMatch, "Dockerfile.dev must pin rust:<channel>-bookworm by sha256 digest");
  assert.equal(
    rustBaseMatch[1],
    channel,
    "Dockerfile.dev rust base tag must match rust-toolchain.toml channel",
  );
  assert.match(
    dockerfileDev,
    /^RUN cargo build --release --locked --bin fallow$/mu,
    "Dockerfile.dev must pass --locked to cargo build",
  );

  const dockerfile = readFileSync("Dockerfile", "utf8");
  assert.match(
    dockerfile,
    /curl --proto '=https' --tlsv1\.2\b/u,
    "Dockerfile must enforce HTTPS and TLS >= 1.2 on curl downloads",
  );

  const compose = readFileSync("examples/docker/compose.yaml", "utf8");
  assert.match(compose, /HOME=\/tmp/u, "examples/docker/compose.yaml must set HOME=/tmp");

  const dependabot = readFileSync(".github/dependabot.yml", "utf8");
  const dockerUpdate = dependabot
    .split(/(?=^  - package-ecosystem: )/mu)
    .find((candidate) => candidate.includes("package-ecosystem: docker"));
  assert.ok(dockerUpdate, "missing Dependabot docker update");
  assert.match(
    dockerUpdate,
    /^\s+- dependency-name:\s*"?rust"?$/mu,
    "Dependabot docker update must ignore rust so Dockerfile.dev stays locked to rust-toolchain.toml",
  );

  const dockerignoreLines = readFileSync(".dockerignore", "utf8")
    .split(/\r?\n/u)
    .map((line) => line.trim())
    .filter(Boolean);
  assert.equal(
    dockerignoreLines.some((line) => line.includes("npm/fallow/skills")),
    false,
    ".dockerignore must not exclude npm/fallow/skills (embedded at compile time)",
  );
  for (const required of [
    ".plans",
    ".internal",
    ".cargo/*",
    "!.cargo/config.toml",
    ".env",
    "**/.env",
    "**/.env.*",
    "**/.npmrc",
    "**/*.key",
    "**/*.pem",
  ]) {
    assert.ok(dockerignoreLines.includes(required), `.dockerignore must contain ${required}`);
  }
  assert.equal(
    dockerignoreLines.includes(".plans/"),
    false,
    ".dockerignore must use .plans without a trailing slash so symlinked .plans is ignored",
  );
  assert.equal(
    dockerignoreLines.includes(".internal/"),
    false,
    ".dockerignore must use .internal without a trailing slash",
  );
});

const nonTestMjsFilesUnder = (root) =>
  readdirSync(root, { withFileTypes: true }).flatMap((entry) => {
    if (entry.name === "node_modules") return [];
    const relative = `${root}/${entry.name}`;
    if (entry.isDirectory()) return nonTestMjsFilesUnder(relative);
    if (entry.name.endsWith(".mjs") && !entry.name.endsWith(".test.mjs")) return [relative];
    return [];
  });

const ENTRY_GUARD_HELPERS = new Set(["scripts/lib/cli-entry.mjs", ".github/scripts/cli-entry.mjs"]);

const stripJsComments = (source) => {
  let out = "";
  let i = 0;
  while (i < source.length) {
    const ch = source[i];
    const next = source[i + 1];
    if (ch === "'" || ch === '"' || ch === "`") {
      const quote = ch;
      out += ch;
      i += 1;
      while (i < source.length) {
        const cur = source[i];
        out += cur;
        if (cur === "\\") {
          if (i + 1 < source.length) {
            out += source[i + 1];
            i += 2;
            continue;
          }
          i += 1;
          break;
        }
        i += 1;
        if (cur === quote) break;
      }
      continue;
    }
    if (ch === "/" && next === "/") {
      while (i < source.length && source[i] !== "\n") {
        out += " ";
        i += 1;
      }
      continue;
    }
    if (ch === "/" && next === "*") {
      out += "  ";
      i += 2;
      while (i < source.length && !(source[i] === "*" && source[i + 1] === "/")) {
        out += source[i] === "\n" ? "\n" : " ";
        i += 1;
      }
      if (i < source.length) {
        out += "  ";
        i += 2;
      }
      continue;
    }
    out += ch;
    i += 1;
  }
  return out;
};

const INLINE_SAFE_ENTRY_GUARD =
  /try\s*\{[\s\S]*?realpathSync\s*\(\s*process\.argv\[1\]\s*\)[\s\S]*?realpathSync\s*\(\s*fileURLToPath\s*\(\s*import\.meta\.url\s*\)\s*\)[\s\S]*?\}\s*catch/gu;

const entryGuardViolations = (relativePath, source) => {
  const code = stripJsComments(source);
  const issues = [];
  if (/\bimport\.meta\.main\b/u.test(code)) {
    issues.push(
      `${relativePath}: uses import.meta.main (undefined on Node 22.13..22.17); use isDirectInvocation(import.meta.url)`,
    );
  }
  if (ENTRY_GUARD_HELPERS.has(relativePath)) return issues;
  const remaining = code.replace(INLINE_SAFE_ENTRY_GUARD, "");
  const comparesArgv1 =
    remaining.includes("process.argv[1]") &&
    (remaining.includes("import.meta.url") ||
      remaining.includes("import.meta.filename") ||
      remaining.includes("fileURLToPath") ||
      remaining.includes("pathToFileURL"));
  if (comparesArgv1) {
    issues.push(
      `${relativePath}: compares process.argv[1] without symlink-safe realpathSync inside try/catch; use isDirectInvocation(import.meta.url)`,
    );
  }
  return issues;
};

test("CLI scripts use symlink-safe entry-point guards compatible with Node 22.13+", () => {
  const files = [...nonTestMjsFilesUnder("scripts"), ...nonTestMjsFilesUnder(".github/scripts")];
  assert.ok(files.length > 0, "expected .mjs scripts under scripts/ and .github/scripts/");
  const violations = files.flatMap((file) =>
    entryGuardViolations(file, readFileSync(file, "utf8")),
  );
  assert.deepEqual(violations, []);

  // `.github/scripts/cli-entry.mjs` stays self-contained so CI scripts never
  // reach into `../../scripts/` and stays identical to `scripts/lib/cli-entry.mjs`.
  const githubHelper = readFileSync(".github/scripts/cli-entry.mjs", "utf8");
  const scriptsHelper = readFileSync("scripts/lib/cli-entry.mjs", "utf8");
  assert.doesNotMatch(githubHelper, /from\s+["']\.\.\//u);
  assert.equal(githubHelper, scriptsHelper);

  // Mutation controls: reject import.meta.main (including after string literals
  // containing `//` or `/*`), lexical argv[1] guards, import.meta.filename,
  // unguarded realpathSync, and mixed safe+lexical guards.
  assert.equal(entryGuardViolations("scripts/a.mjs", "if (import.meta.main) main();").length, 1);
  assert.equal(
    entryGuardViolations(
      "scripts/a-url.mjs",
      'const u = "https://example.test"; if (import.meta.main) main();',
    ).length,
    1,
  );
  assert.equal(
    entryGuardViolations(
      "scripts/a-glob.mjs",
      'const g = "scripts/**"; if (import.meta.main) main(); const h = "*/x";',
    ).length,
    1,
  );
  assert.equal(
    entryGuardViolations(
      "scripts/b.mjs",
      "if (process.argv[1] === fileURLToPath(import.meta.url)) main();",
    ).length,
    1,
  );
  assert.equal(
    entryGuardViolations(
      "scripts/b-filename.mjs",
      "if (process.argv[1] === import.meta.filename) main();",
    ).length,
    1,
  );
  assert.equal(
    entryGuardViolations(
      "scripts/c.mjs",
      "if (import.meta.url === pathToFileURL(process.argv[1]).href) main();",
    ).length,
    1,
  );
  assert.equal(
    entryGuardViolations(
      "scripts/d.mjs",
      "if (process.argv[1] && realpathSync(process.argv[1]) === realpathSync(fileURLToPath(import.meta.url))) main();",
    ).length,
    1,
  );
  assert.equal(
    entryGuardViolations(
      "scripts/e-mixed.mjs",
      "const ok = () => { try { return realpathSync(process.argv[1]) === realpathSync(fileURLToPath(import.meta.url)); } catch { return false; } };\nif (process.argv[1] === fileURLToPath(import.meta.url)) main();",
    ).length,
    1,
  );
  assert.deepEqual(
    entryGuardViolations(
      "scripts/ok-helper.mjs",
      "if (isDirectInvocation(import.meta.url)) main();",
    ),
    [],
  );
  assert.deepEqual(
    entryGuardViolations(
      "scripts/ok-inline.mjs",
      "const isDirectRun = () => { try { return process.argv[1] !== undefined && realpathSync(process.argv[1]) === realpathSync(fileURLToPath(import.meta.url)); } catch { return false; } };",
    ),
    [],
  );
});
