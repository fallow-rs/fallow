import { existsSync } from "node:fs";
import { isAbsolute, relative, resolve as resolvePath } from "node:path";

const REQUIRED_GATES = [
  "minimum_confirmation_precision",
  "minimum_checked_confirmation_yield",
  "minimum_checked_candidates",
  "minimum_correct_unused_retention",
  "maximum_abstention",
  "maximum_blocking_diagnostics_share",
  "maximum_p95_marginal_overhead_ms",
  "maximum_p95_refined_rss_kb",
];

/** The commands of the corpus runner. */
export const COMMANDS = new Set([
  "prepare",
  "discover",
  "measure",
  "focused",
  "evidence",
  "adjudicate",
  "verify-ledger",
  "summarize",
  "verify-publication",
  "supplemental",
  "capabilities",
  "review-packets",
  "record-reviews",
  "fetch-fixtures",
  "release-check",
]);

export const corpusUsage = ({
  defaultDiscoveryRuns,
  defaultRuns,
  defaultWarmups,
}) => `Usage: node scripts/type-aware-corpus.mjs <command> [options]

Commands:
  prepare        Materialize clean worktrees at the pinned public refs
  discover       Run baseline and refined discovery for the pinned corpus
  measure        Warm up, then alternate baseline/refined release runs
  focused        Run the candidate-bearing semantic edge-case suite
  evidence       Create or refresh the manual evidence ledger template
  review-packets Write one source review packet per project below review/
  record-reviews Write the independent reviews from the reviewer files
  adjudicate     Apply the checked-in review decisions to the evidence ledger
  verify-ledger  Require truth status and source evidence for every candidate
  summarize      Verify the ledger and write compact gate metrics
  verify-publication  Check tracked evidence and summary for generator drift
  supplemental   Regenerate and verify the clean public Vitest smoke
  capabilities   Prove all five semantic capabilities on Astro and Vitest
  fetch-fixtures Clone each missing fixture at its pinned ref with depth 1
  release-check  Run prepare, discover, evidence and adjudicate, and fail when
                 the evidence no longer matches the tracked reviews

Options:
  --manifest PATH     Default: benchmarks/type-aware-corpus.json
  --project ID        Select one project, repeatable
  --fallow-bin PATH   Default: target/release/fallow
  --sidecar-bin PATH  Required for discover, measure, focused, evidence, summarize, verify-publication, supplemental, and release-check
  --out-dir PATH      Isolated artifact directory, required with --project
  --discovery-runs N  Repeated normalized discovery runs, default: ${defaultDiscoveryRuns}
  --runs N            Measured pairs per project, default: ${defaultRuns}
  --warmups N         Warmup pairs per project, default: ${defaultWarmups}
  --reviews DIR       Reviewer files <DIR>/<project>/<reviewer>.json for record-reviews

Canonical artifacts are written below target/type-aware-corpus. Corpus projects are read-only.`;

/** The manifest projects that `--project` selects, or all projects. */
export const selectProjects = (manifest, selectedIds, fail) => {
  if (selectedIds.length === 0) return manifest.projects;
  const selected = new Set(selectedIds);
  for (const id of selected) {
    if (!manifest.projects.some((project) => project.id === id)) fail(`unknown project: ${id}`);
  }
  return manifest.projects.filter((project) => selected.has(project.id));
};

/** The line that a successful command prints. */
export const successMessage = (options, artifacts) => {
  const messages = {
    "verify-ledger": "verify-ledger: evidence ledger is valid",
    "verify-publication": "verify-publication: tracked evidence matches the generator",
    supplemental: `supplemental: artifact written to ${artifacts.supplemental}`,
    capabilities: `capabilities: artifact written to ${artifacts.capabilities}`,
    "record-reviews": `record-reviews: review decisions written to ${artifacts.adjudication}`,
    "fetch-fixtures": "fetch-fixtures: each fixture holds its pinned ref",
    "release-check": "release-check: the corpus evidence matches the tracked reviews",
  };
  return messages[options.command] ?? `${options.command}: artifacts written to ${options.outDir}`;
};

const requireValid = (condition, message, fail) => {
  if (!condition) fail(message);
};

const validateGate = (gates, gate, fail) => {
  requireValid(
    [Number.isFinite(gates[gate]), gates[gate] >= 0].every(Boolean),
    `manifest gates.${gate} must be a non-negative number`,
    fail,
  );
};

const validateProjectIdentity = (project, seen, dependencies) => {
  const { fail, isObject, nonEmptyString, requiredProjects } = dependencies;
  requireValid(isObject(project), "every manifest project must be an object", fail);
  nonEmptyString(project.id, "project.id");
  requireValid(!seen.has(project.id), `duplicate project id: ${project.id}`, fail);
  seen.add(project.id);
  const expectedRole = requiredProjects.get(project.id);
  requireValid(Boolean(expectedRole), `unexpected corpus project: ${project.id}`, fail);
  requireValid(project.role === expectedRole, `${project.id} role must be ${expectedRole}`, fail);
};

const validateProjectSource = (project, dependencies) => {
  const { fail, nonEmptyString, normalizedRelativePath } = dependencies;
  nonEmptyString(project.label, `${project.id}.label`);
  nonEmptyString(project.repo, `${project.id}.repo`);
  nonEmptyString(project.ref, `${project.id}.ref`);
  requireValid(
    /^[A-Za-z0-9_.-]+\/[A-Za-z0-9_.-]+$/.test(project.repo),
    `${project.id}.repo must be a public owner/repository slug`,
    fail,
  );
  const fixture = normalizedRelativePath(project.fixture, `${project.id}.fixture`);
  const expectedFixture = `benchmarks/fixtures/real-world/${project.id}`;
  requireValid(
    fixture === expectedFixture,
    `${project.id}.fixture must be ${expectedFixture}`,
    fail,
  );
};

const validStringList = (values) =>
  Array.isArray(values) &&
  values.every((value) => typeof value === "string" && value.trim() !== "");

/**
 * The Fallow config that a project with `entry` or `ignore_patterns` runs
 * with, or null.
 */
export const projectFallowConfig = (project) => {
  const config = {
    ...(project.entry === undefined ? {} : { entry: project.entry }),
    ...(project.ignore_patterns === undefined ? {} : { ignorePatterns: project.ignore_patterns }),
  };
  return Object.keys(config).length === 0 ? null : config;
};

/** The manifest fields of each project that bind discovery, measurements and the ledger. */
export const corpusIdentity = (projects) =>
  projects.map(({ id, repo, ref, role, candidate_expectation, entry, ignore_patterns }) => ({
    id,
    repo,
    ref,
    role,
    candidate_expectation,
    ...(entry === undefined ? {} : { entry }),
    ...(ignore_patterns === undefined ? {} : { ignore_patterns }),
  }));

/**
 * Errors for declared entry files that are not relative paths inside the
 * fixture or that the fixture does not contain. A renamed entry file would
 * otherwise drop out of both runs without notice.
 */
export const declaredEntryErrors = (project, root) =>
  (project.entry ?? []).flatMap((entry) => {
    const path = resolvePath(root, entry);
    const inside = !isAbsolute(entry) && !relative(root, path).startsWith("..");
    if (!inside) return [`${project.id} entry ${entry} must be a relative path inside the fixture`];
    return existsSync(path)
      ? []
      : [`${project.id} entry ${entry} is missing from the prepared fixture`];
  });

const validateProjectContract = (project, fail) => {
  const expectation = project.role === "zero-control" ? "zero" : "nonzero";
  requireValid(
    project.candidate_expectation === expectation,
    `${project.id}.candidate_expectation must be ${expectation}`,
    fail,
  );
  requireValid(
    validStringList(project.feature_buckets),
    `${project.id}.feature_buckets must be an array of non-empty strings`,
    fail,
  );
  const accuracyNeedsBucket =
    project.role === "accuracy-core" && project.feature_buckets.length === 0;
  requireValid(
    !accuracyNeedsBucket,
    `${project.id} must declare at least one semantic feature bucket`,
    fail,
  );
  requireValid(
    new Set(project.feature_buckets).size === project.feature_buckets.length,
    `${project.id}.feature_buckets must be unique`,
    fail,
  );
};

/**
 * Validates an optional list of paths that changes both corpus runs, and its
 * reason. The summary states the reason, so a reader knows why the run of
 * the project differs from a plain run.
 */
const validateReasonedList = (project, listKey, reasonKey, fail) => {
  const list = project[listKey];
  const reason = project[reasonKey];
  if (list === undefined && reason === undefined) return;
  requireValid(
    Array.isArray(list) && list.length > 0 && validStringList(list),
    `${project.id}.${listKey} must be a non-empty array of non-empty strings`,
    fail,
  );
  requireValid(new Set(list).size === list.length, `${project.id}.${listKey} must be unique`, fail);
  requireValid(
    typeof reason === "string" && reason.trim() !== "",
    `${project.id}.${reasonKey} must be a non-empty string`,
    fail,
  );
};

/**
 * Optional `ignore_patterns` remove paths of a fixture from both corpus runs,
 * for example a generated copy of the source that Fallow cannot see as public
 * API. Optional `entry` files add the entry points that a build script names
 * and that no Fallow plugin reads. Each list needs a reason.
 */
const validateProjectPaths = (project, fail) => {
  validateReasonedList(project, "ignore_patterns", "ignore_reason", fail);
  validateReasonedList(project, "entry", "entry_reason", fail);
};

const validateProject = (project, seen, dependencies) => {
  validateProjectIdentity(project, seen, dependencies);
  validateProjectSource(project, dependencies);
  validateProjectContract(project, dependencies.fail);
  validateProjectPaths(project, dependencies.fail);
};

export const validateManifest = (manifest, dependencies) => {
  const { fail, isObject, requiredProjects } = dependencies;
  requireValid(
    isObject(manifest) && manifest.schema_version === 1,
    "manifest schema_version must be 1",
    fail,
  );
  requireValid(
    manifest.artifact_directory === "target/type-aware-corpus",
    "manifest artifact_directory must be target/type-aware-corpus",
    fail,
  );
  requireValid(isObject(manifest.gates), "manifest gates must be an object", fail);
  REQUIRED_GATES.forEach((gate) => validateGate(manifest.gates, gate, fail));
  requireValid(
    Array.isArray(manifest.projects) && manifest.projects.length === requiredProjects.size,
    `manifest must contain exactly ${requiredProjects.size} corpus projects`,
    fail,
  );
  const seen = new Set();
  manifest.projects.forEach((project) => validateProject(project, seen, dependencies));
  requiredProjects.forEach((_role, id) =>
    requireValid(seen.has(id), `manifest is missing required project: ${id}`, fail),
  );
  return manifest;
};

const resolvePathOption = (options, field, value, resolve) => {
  options[field] = resolve(value);
};

const positiveInteger = (fail) => (value, name) => {
  const parsed = Number.parseInt(value, 10);
  if (!Number.isSafeInteger(parsed) || parsed <= 0) fail(`${name} must be a positive integer`);
  return parsed;
};

const optionValue = (fail) => (argv, index, option) => {
  const value = argv[index + 1];
  if (!value) fail(`${option} requires a value`);
  return value;
};

const positiveIntegerOption = (options, field, value, parsePositiveInteger, option) => {
  options[field] = parsePositiveInteger(value, option);
};

const optionHandlers = (dependencies) => ({
  "--manifest": (options, value) =>
    resolvePathOption(options, "manifest", value, dependencies.resolve),
  "--fallow-bin": (options, value) =>
    resolvePathOption(options, "fallowBin", value, dependencies.resolve),
  "--sidecar-bin": (options, value) =>
    resolvePathOption(options, "sidecarBin", value, dependencies.resolve),
  "--out-dir": (options, value) => {
    resolvePathOption(options, "outDir", value, dependencies.resolve);
    options.outDirExplicit = true;
  },
  "--discovery-runs": (options, value, option) =>
    positiveIntegerOption(
      options,
      "discoveryRuns",
      value,
      dependencies.parsePositiveInteger,
      option,
    ),
  "--runs": (options, value, option) =>
    positiveIntegerOption(options, "runs", value, dependencies.parsePositiveInteger, option),
  "--warmups": (options, value, option) =>
    positiveIntegerOption(options, "warmups", value, dependencies.parsePositiveInteger, option),
  "--project": (options, value) => options.projects.push(value),
  "--reviews": (options, value) =>
    resolvePathOption(options, "reviewsDir", value, dependencies.resolve),
});

const parseOption = (argv, index, options, handlers, dependencies) => {
  const option = argv[index];
  const handler = handlers[option];
  requireValid(Boolean(handler), `unknown option: ${option}`, dependencies.fail);
  const value = dependencies.readOptionValue(argv, index, option);
  handler(options, value, option);
};

export const parseArgs = (argv, parseDependencies) => {
  const dependencies = {
    parsePositiveInteger: positiveInteger(parseDependencies.fail),
    readOptionValue: optionValue(parseDependencies.fail),
    ...parseDependencies,
  };
  const command = argv[0];
  if (dependencies.helpCommands.has(command)) return { command: "help" };
  requireValid(
    dependencies.commands.has(command),
    `unknown command: ${command}`,
    dependencies.fail,
  );
  const options = { command, ...dependencies.defaults(), projects: [], outDirExplicit: false };
  const handlers = optionHandlers(dependencies);
  for (let index = 1; index < argv.length; index += 2) {
    parseOption(argv, index, options, handlers, dependencies);
  }
  return options;
};
