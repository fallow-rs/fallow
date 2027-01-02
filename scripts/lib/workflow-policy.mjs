import { JSON_SCHEMA, dump, load } from "js-yaml";

export const COMMIT_SHA_REF = /@[0-9a-f]{40}$/u;
export const DOCKER_DIGEST_REF = /@sha256:[0-9a-f]{64}$/u;
export const PERMISSION_LEVELS = { none: 0, read: 1, write: 2 };
export const TEST_COMMAND =
  /cargo (?:test|nextest|llvm-cov)|node --test|npm (?:run )?test\b|npm run verify|vitest|scripts\/test-/u;
export const GIT_MAINTENANCE_ENV = {
  GIT_CONFIG_COUNT: "2",
  GIT_CONFIG_KEY_0: "maintenance.auto",
  GIT_CONFIG_VALUE_0: "false",
  GIT_CONFIG_KEY_1: "gc.auto",
  GIT_CONFIG_VALUE_1: "0",
};
const GIT_CONFIG_ENV_KEY = /^GIT_CONFIG_(?:COUNT|KEY_\d+|VALUE_\d+)$/u;
const LOCAL_WORKFLOW_USES = /^\.\/(\.github\/workflows\/[\w.-]+\.ya?ml)$/u;

const isPlainObject = (value) =>
  value !== null && typeof value === "object" && !Array.isArray(value);

/** Parses a GitHub Actions workflow or composite action with YAML 1.2 JSON schema. */
export const parseWorkflow = (source, filename = "<workflow>") => {
  const doc = load(source, { filename, schema: JSON_SCHEMA });
  if (!isPlainObject(doc)) {
    throw new Error(`${filename}: expected a YAML mapping at document root`);
  }
  return doc;
};

/** Serializes a workflow object back to YAML text. */
export const dumpWorkflow = (doc) => dump(doc, { lineWidth: -1, noRefs: true });

/** Returns the trigger event names declared under `on`. */
export const workflowTriggers = (doc) => {
  const triggers = doc?.on;
  if (typeof triggers === "string") return [triggers];
  if (Array.isArray(triggers)) return triggers.filter((item) => typeof item === "string");
  if (isPlainObject(triggers)) return Object.keys(triggers);
  return [];
};

/** Returns the jobs mapping of a parsed workflow, or an empty object. */
export const workflowJobs = (doc) => (isPlainObject(doc?.jobs) ? doc.jobs : {});

/** Returns the list of job names listed under `job.needs`. */
export const jobNeeds = (job) => {
  const needs = job?.needs;
  if (needs === undefined || needs === null) return [];
  if (typeof needs === "string") return [needs];
  if (Array.isArray(needs)) return needs.map(String);
  return [];
};

/**
 * Returns the static environment name of a job, `undefined` when absent, or
 * `null` when the environment uses an expression or unsupported form.
 */
export const jobEnvironment = (job) => {
  const environment = job?.environment;
  if (environment === undefined) return undefined;
  if (typeof environment === "string") {
    if (environment.length === 0 || /\$\{\{/u.test(environment)) return null;
    return environment;
  }
  if (isPlainObject(environment)) {
    const { name } = environment;
    if (typeof name === "string" && name.length > 0 && !/\$\{\{/u.test(name)) return name;
    return null;
  }
  return null;
};

/** Returns the `strategy.matrix.include` entries of a job. */
export const matrixInclude = (job) =>
  Array.isArray(job?.strategy?.matrix?.include) ? job.strategy.matrix.include : [];

/** Returns every `run` step from a workflow or composite action with its working directory. */
export const commandSteps = (doc) => {
  const steps = [];
  if (isPlainObject(doc?.jobs)) {
    for (const [jobName, job] of Object.entries(doc.jobs)) {
      if (!isPlainObject(job) || !Array.isArray(job.steps)) continue;
      const jobDir =
        typeof job.defaults?.run?.["working-directory"] === "string"
          ? job.defaults.run["working-directory"]
          : ".";
      for (const step of job.steps) {
        if (!isPlainObject(step) || typeof step.run !== "string") continue;
        const dir =
          typeof step["working-directory"] === "string" ? step["working-directory"] : jobDir;
        steps.push({
          jobName,
          stepName: typeof step.name === "string" ? step.name : "",
          dir,
          run: step.run,
          lines: step.run.split(/\r?\n/u),
        });
      }
    }
  }
  if (isPlainObject(doc?.runs) && Array.isArray(doc.runs.steps)) {
    for (const step of doc.runs.steps) {
      if (!isPlainObject(step) || typeof step.run !== "string") continue;
      const dir = typeof step["working-directory"] === "string" ? step["working-directory"] : ".";
      steps.push({
        jobName: "runs",
        stepName: typeof step.name === "string" ? step.name : "",
        dir,
        run: step.run,
        lines: step.run.split(/\r?\n/u),
      });
    }
  }
  return steps;
};

const checkUsesRef = (uses, location, violations) => {
  if (typeof uses !== "string") return;
  if (uses.startsWith("./")) return;
  if (uses.startsWith("docker://")) {
    if (!DOCKER_DIGEST_REF.test(uses)) {
      violations.push(`${location}: docker reference ${uses} must pin a sha256 digest`);
    }
    return;
  }
  if (!COMMIT_SHA_REF.test(uses)) {
    violations.push(`${location}: action reference ${uses} must pin a 40-character commit SHA`);
  }
};

/** Verifies every external action and reusable workflow reference pins a full commit SHA. */
export const checkPinnedActionShas = (doc, filename) => {
  const violations = [];
  for (const [jobName, job] of Object.entries(workflowJobs(doc))) {
    if (!isPlainObject(job)) continue;
    checkUsesRef(job.uses, `${filename} job ${jobName}`, violations);
    for (const [index, step] of (Array.isArray(job.steps) ? job.steps : []).entries()) {
      if (!isPlainObject(step)) continue;
      const label = typeof step.name === "string" ? step.name : `step ${index + 1}`;
      checkUsesRef(step.uses, `${filename} job ${jobName} (${label})`, violations);
    }
  }
  if (isPlainObject(doc?.runs) && Array.isArray(doc.runs.steps)) {
    for (const [index, step] of doc.runs.steps.entries()) {
      if (!isPlainObject(step)) continue;
      const label = typeof step.name === "string" ? step.name : `step ${index + 1}`;
      checkUsesRef(step.uses, `${filename} (${label})`, violations);
    }
  }
  return violations;
};

const validatePermissionMap = (permissions, location, allowWrite, violations) => {
  if (!isPlainObject(permissions)) {
    violations.push(`${location}: permissions must be an explicit mapping`);
    return;
  }
  for (const [scope, level] of Object.entries(permissions)) {
    if (typeof level !== "string" || !(level in PERMISSION_LEVELS)) {
      violations.push(`${location}: invalid permission level ${String(level)} for ${scope}`);
      continue;
    }
    if (!allowWrite && level === "write") {
      violations.push(`${location}: top-level permissions must not grant ${scope}: write`);
    }
  }
};

/** Verifies top-level and job permissions are explicit and least-privilege. */
export const checkExplicitPermissions = (doc, filename) => {
  const violations = [];
  if (doc.permissions === undefined) {
    violations.push(`${filename}: missing top-level permissions block`);
  } else {
    validatePermissionMap(doc.permissions, filename, false, violations);
  }
  for (const [jobName, job] of Object.entries(workflowJobs(doc))) {
    if (!isPlainObject(job) || job.permissions === undefined) continue;
    validatePermissionMap(job.permissions, `${filename} job ${jobName}`, true, violations);
  }
  return violations;
};

/** Verifies no workflow uses `pull_request_target` and only reviewed workflows run on pull requests. */
export const checkPullRequestTriggers = (workflows, allowedPullRequestWorkflows) => {
  const violations = [];
  const pullRequestFiles = [];
  for (const { file, doc } of workflows) {
    const triggers = workflowTriggers(doc);
    if (triggers.includes("pull_request_target")) {
      violations.push(`${file}: pull_request_target trigger is forbidden`);
    }
    if (triggers.includes("pull_request")) {
      pullRequestFiles.push(file);
    }
  }
  const allowed = new Set(allowedPullRequestWorkflows);
  const actual = new Set(pullRequestFiles);
  for (const file of pullRequestFiles.toSorted()) {
    if (!allowed.has(file)) {
      violations.push(`${file}: unreviewed pull_request trigger`);
    }
  }
  for (const file of [...allowed].toSorted()) {
    if (!actual.has(file)) {
      violations.push(`${file}: listed in PULL_REQUEST_WORKFLOWS without a pull_request trigger`);
    }
  }
  return violations;
};

/**
 * Verifies Dependabot auto-merge uses `pull_request` on `main`, checks actor plus PR author,
 * grants the job only `pull-requests: read`, and does not check out the repository.
 */
export const checkDependabotAutoMerge = (doc, filename) => {
  const violations = [];
  const triggers = workflowTriggers(doc);
  if (triggers.includes("pull_request_target")) {
    violations.push(`${filename}: must not trigger on pull_request_target`);
  }
  const branches = doc?.on?.pull_request?.branches;
  if (!Array.isArray(branches) || branches.length !== 1 || branches[0] !== "main") {
    violations.push(`${filename}: must trigger on pull_request targeting [main]`);
  }
  const jobs = Object.entries(workflowJobs(doc));
  if (jobs.length === 0) {
    violations.push(`${filename}: missing jobs`);
    return violations;
  }
  for (const [jobName, job] of jobs) {
    const condition = typeof job?.if === "string" ? job.if : "";
    if (!condition.includes("github.actor == 'dependabot[bot]'")) {
      violations.push(`${filename} job ${jobName}: must guard github.actor == 'dependabot[bot]'`);
    }
    if (!condition.includes("github.event.pull_request.user.login == 'dependabot[bot]'")) {
      violations.push(
        `${filename} job ${jobName}: must guard github.event.pull_request.user.login == 'dependabot[bot]'`,
      );
    }
    const permissions = isPlainObject(job?.permissions) ? Object.entries(job.permissions) : [];
    if (permissions.map((entry) => entry.join(": ")).join() !== "pull-requests: read") {
      violations.push(`${filename} job ${jobName}: must grant only pull-requests: read`);
    }
    if ((job?.steps ?? []).some((step) => step?.uses?.startsWith("actions/checkout@"))) {
      violations.push(`${filename} job ${jobName}: must not check out the repository`);
    }
  }
  return violations;
};

/** Verifies the Dependabot caller pins the org workflow, guards forks, and avoids `secrets: inherit`. */
export const checkDependabotCaller = (doc, filename) => {
  const violations = [];
  const branches = doc?.on?.workflow_run?.branches;
  if (!Array.isArray(branches) || !branches.includes("dependabot/**")) {
    violations.push(`${filename}: workflow_run must filter branches ['dependabot/**']`);
  }
  const topPermissions = isPlainObject(doc.permissions) ? doc.permissions : {};
  for (const scope of ["contents", "id-token"]) {
    if (topPermissions[scope] === "write") {
      violations.push(`${filename}: top-level permissions must not grant ${scope}: write`);
    }
  }
  let foundCaller = false;
  for (const [jobName, job] of Object.entries(workflowJobs(doc))) {
    if (!isPlainObject(job)) continue;
    const jobPermissions = isPlainObject(job.permissions) ? job.permissions : {};
    for (const scope of ["contents", "id-token"]) {
      if (jobPermissions[scope] === "write") {
        violations.push(`${filename} job ${jobName}: must not grant ${scope}: write`);
      }
    }
    if (job.secrets === "inherit") {
      violations.push(`${filename} job ${jobName}: must pass each secret by name, not inherit`);
    }
    if (typeof job.uses === "string") {
      foundCaller = true;
      if (
        !/^fallow-rs\/\.github\/\.github\/workflows\/dependabot\.yml@[0-9a-f]{40}$/u.test(job.uses)
      ) {
        violations.push(`${filename} job ${jobName}: must pin org dependabot workflow by SHA`);
      }
      const condition = typeof job.if === "string" ? job.if : "";
      if (
        !condition.includes(
          "github.event.workflow_run.head_repository.full_name == github.repository",
        )
      ) {
        violations.push(`${filename} job ${jobName}: must guard against fork workflow_run events`);
      }
    }
  }
  if (!foundCaller) {
    violations.push(`${filename}: missing reusable workflow caller job`);
  }
  return violations;
};

/** Verifies `actions/checkout` steps set `persist-credentials: false`. */
export const checkCheckoutHardening = (doc, filename, { requireAllCheckouts = true } = {}) => {
  const violations = [];
  for (const [jobName, job] of Object.entries(workflowJobs(doc))) {
    if (!isPlainObject(job) || !Array.isArray(job.steps)) continue;
    if (!requireAllCheckouts && job.environment === undefined) continue;
    for (const [index, step] of job.steps.entries()) {
      if (!isPlainObject(step) || typeof step.uses !== "string") continue;
      if (!step.uses.startsWith("actions/checkout@")) continue;
      if (step.with?.["persist-credentials"] !== false) {
        const label = typeof step.name === "string" ? step.name : `step ${index + 1}`;
        violations.push(
          `${filename} job ${jobName} (${label}): actions/checkout must set persist-credentials: false`,
        );
      }
    }
  }
  return violations;
};

/** Verifies `npm ci` and `pnpm install` steps in parsed `run` blocks enforce lifecycle hardening. */
export const checkPackageManagerHardening = (
  doc,
  filename,
  { checkNpm = false, checkPnpm = false } = {},
) => {
  const violations = [];
  let npmCount = 0;
  let pnpmCount = 0;
  for (const step of commandSteps(doc)) {
    for (const line of step.lines) {
      const trimmed = line.trimStart();
      if (trimmed.startsWith("#")) continue;
      if (checkNpm && /\bnpm ci\b/u.test(trimmed)) {
        npmCount += 1;
        if (!trimmed.includes("--ignore-scripts")) {
          violations.push(
            `${filename} job ${step.jobName}: npm ci permits lifecycle scripts: ${trimmed}`,
          );
        }
      }
      if (checkPnpm && /\bpnpm install\b/u.test(trimmed)) {
        pnpmCount += 1;
        if (!trimmed.includes("--frozen-lockfile")) {
          violations.push(
            `${filename} job ${step.jobName}: pnpm install resolves a new graph: ${trimmed}`,
          );
        }
        if (!trimmed.includes("--ignore-scripts")) {
          violations.push(
            `${filename} job ${step.jobName}: pnpm install permits lifecycle scripts: ${trimmed}`,
          );
        }
      }
    }
  }
  if (checkNpm && npmCount === 0) {
    violations.push(`${filename}: expected at least one npm ci command`);
  }
  if (checkPnpm && pnpmCount === 0) {
    violations.push(`${filename}: expected at least one pnpm install command`);
  }
  return violations;
};

/** Returns true when any non-comment `run` line in the workflow invokes a test runner. */
export const workflowRunsTests = (doc) =>
  commandSteps(doc).some((step) =>
    step.lines.some((line) => !line.trimStart().startsWith("#") && TEST_COMMAND.test(line)),
  );

/** Verifies test workflows disable git automatic maintenance only in top-level `env`. */
export const checkGitMaintenanceHardening = (doc, filename) => {
  const violations = [];
  const runsTests = workflowRunsTests(doc);
  if (runsTests) {
    const topEnv = isPlainObject(doc.env) ? doc.env : null;
    if (!topEnv) {
      violations.push(`${filename}: runs tests without top-level env git maintenance settings`);
    } else {
      for (const [key, expected] of Object.entries(GIT_MAINTENANCE_ENV)) {
        if (String(topEnv[key] ?? "") !== expected) {
          violations.push(`${filename}: top-level env must set ${key}: '${expected}'`);
        }
      }
    }
  }
  for (const [jobName, job] of Object.entries(workflowJobs(doc))) {
    if (!isPlainObject(job)) continue;
    if (isPlainObject(job.env)) {
      for (const key of Object.keys(job.env)) {
        if (GIT_CONFIG_ENV_KEY.test(key)) {
          violations.push(`${filename} job ${jobName}: sets ${key} below top-level env`);
        }
      }
    }
    for (const [index, step] of (Array.isArray(job.steps) ? job.steps : []).entries()) {
      if (!isPlainObject(step) || !isPlainObject(step.env)) continue;
      for (const key of Object.keys(step.env)) {
        if (GIT_CONFIG_ENV_KEY.test(key)) {
          const label = typeof step.name === "string" ? step.name : `step ${index + 1}`;
          violations.push(`${filename} job ${jobName} (${label}): sets ${key} below top-level env`);
        }
      }
    }
  }
  return violations;
};

/** Verifies credential-environment jobs require the `release-approval` job and cannot bypass it. */
export const checkCredentialEnvironmentApproval = (
  workflows,
  credentialEnvironments = new Set(["release", "windows-signing"]),
) => {
  const violations = [];
  let credentialJobCount = 0;
  for (const { file, doc } of workflows) {
    const jobs = workflowJobs(doc);
    const environments = new Map(
      Object.entries(jobs).map(([name, job]) => [name, jobEnvironment(job)]),
    );
    for (const [name, job] of Object.entries(jobs)) {
      const environment = environments.get(name);
      if (environment === null) {
        violations.push(`${file}: ${name} names an environment in an unchecked form`);
        continue;
      }
      if (environment === "release-approval") {
        if (name !== "release-approval") {
          violations.push(`${file}: ${name} must not use the release-approval environment`);
        }
        if (!isPlainObject(job.permissions) || Object.keys(job.permissions).length !== 0) {
          violations.push(`${file}: release-approval job must declare permissions: {}`);
        }
        if (job.uses !== undefined || jobNeeds(job).length > 0) {
          violations.push(`${file}: release-approval job must not declare uses or needs`);
        }
        const serialized = dumpWorkflow(job);
        if (/secrets\.|vars\./u.test(serialized)) {
          violations.push(`${file}: release-approval job must not reference secrets or vars`);
        }
        continue;
      }
      if (!credentialEnvironments.has(environment)) continue;
      credentialJobCount += 1;
      if (!jobNeeds(job).includes("release-approval")) {
        violations.push(`${file}: ${name} runs in ${environment} without release-approval`);
      }
      if (environments.get("release-approval") !== "release-approval") {
        violations.push(
          `${file}: release-approval job must run in the release-approval environment`,
        );
      }
      const condition = typeof job.if === "string" ? job.if : "";
      if (/always\(|failure\(|cancelled\(|success\(/u.test(condition)) {
        violations.push(`${file}: ${name} must not run when release-approval did not succeed`);
      }
    }
  }
  return { violations, credentialJobCount };
};

const effectivePermissions = (doc, job) => {
  const source = job.permissions !== undefined ? job.permissions : doc.permissions;
  return isPlainObject(source) ? source : {};
};

/** Verifies every local reusable workflow caller grants every permission requested by called jobs. */
export const checkReusableWorkflowCallerPermissions = (callerDoc, callerFile, loadWorkflow) => {
  const violations = [];
  let checked = 0;
  for (const [callerName, callerJob] of Object.entries(workflowJobs(callerDoc))) {
    if (!isPlainObject(callerJob) || typeof callerJob.uses !== "string") continue;
    const match = LOCAL_WORKFLOW_USES.exec(callerJob.uses);
    if (!match) continue;
    const calledFile = match[1];
    const calledDoc = loadWorkflow(calledFile);
    const calledJobs = Object.entries(workflowJobs(calledDoc));
    if (calledJobs.length === 0) {
      violations.push(`${callerFile} job ${callerName}: called workflow ${calledFile} has no jobs`);
      continue;
    }
    const callerGrants = effectivePermissions(callerDoc, callerJob);
    for (const [calledName, calledJob] of calledJobs) {
      if (!isPlainObject(calledJob)) continue;
      const requested = effectivePermissions(calledDoc, calledJob);
      for (const [scope, level] of Object.entries(requested)) {
        const grant = callerGrants[scope] ?? "none";
        if ((PERMISSION_LEVELS[level] ?? 99) > (PERMISSION_LEVELS[grant] ?? -1)) {
          violations.push(
            `${calledFile} job ${calledName} requests ${scope}: ${level}, caller ${callerName} grants ${grant}`,
          );
        }
      }
    }
    checked += 1;
  }
  return { violations, checked };
};
