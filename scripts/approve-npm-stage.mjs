// Release step 11: approve the staged `fallow` npm root in one command.
//
// The release workflow stages the `fallow` root instead of publishing it, and
// the maintainer approves the stage with npm 2FA. When an npm CLI login is
// active, this script proves that the staged bytes are the tarball that the
// release run built:
//
// 1. It waits until npm lists exactly one stage of `fallow`, at the version
//    and the dist-tag of the release channel, staged by GitHub Actions. The
//    dist-tag is `latest` for a stable release and `next` for a release
//    candidate. npm fixes it at the stage, so an approval cannot change it.
// 2. It downloads the `npm-tarballs` artifact of the release run and the
//    staged tarball, and requires equal sha256 digests. It requires each
//    platform package that the root pins to be public.
// 3. It runs `npm stage approve` with the terminal attached, for the 2FA.
// 4. It requires the public version and its SLSA provenance on npm. For a
//    release candidate it also requires that `latest` did not move.
//
// A stage at another version or tag, a second stage, or a digest mismatch
// stops the script before the approval. Reject that stage with `npm stage reject` and
// investigate. See "Publish" step 11 in docs/development/release-procedure.md.
//
// Usage: node scripts/approve-npm-stage.mjs --version <X.Y.Z[-rc.N]> --run <id>
//        --commit <sha> [--verify-only] [--wait-minutes 90] [--poll-seconds 30]
//        [--repo owner/name]
// Pass `--verify-only` to run steps 1 and 2 without calling `npm stage approve`,
// then approve the verified stage on npmjs.com. When `--verify-only` runs
// without an active npm CLI login (ENEEDAUTH or E401 from `npm whoami`), it
// skips step 1 and the staged-bytes comparison, verifies the release run,
// computes the built tarball sha256 from `npm-tarballs`, waits up to
// `--wait-minutes` for all pinned platform packages to become public, and
// warns that the staged tarball, its tag, and its actor were not verified.
// Compare the stage on npmjs.com against the printed sha256 or run `npm login`
// and rerun to verify the staged bytes automatically.
// The script requires that run <id> is the release dispatch on `main` for
// that version and commit, before it reads any artifact of the run.

import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

import { parseReleaseVersion } from "./release-channel.mjs";

const PACKAGE = "fallow";
const PINNED_WAIT_MINUTES = 15;
const PROVENANCE = "https://slsa.dev/provenance/v1";
// The trusted publisher of the release workflow stages the root. A stage of
// another identity did not come from a release run.
const STAGER = "GitHub Actions";
const NPM_WEB_STAGES_URL = `https://www.npmjs.com/package/${PACKAGE}?activeTab=versions`;

/** Returns the HTTP status of a HEAD request, or 0 on a network error. */
const headStatus = async (url) => {
  try {
    return (await fetch(url, { method: "HEAD", cache: "no-store" })).status;
  } catch {
    return 0;
  }
};

/** The public tarball URL of an npm package version, for scoped names too. */
export const tarballUrl = (name, version) =>
  `https://registry.npmjs.org/${name}/-/${name.split("/").at(-1)}-${version}.tgz`;

/** Runs a command and captures its output. Throws when the command fails. */
const runCommand = (command, args, { cwd, inherit = false } = {}) => {
  const result = spawnSync(command, args, {
    cwd,
    encoding: "utf8",
    stdio: inherit ? "inherit" : ["ignore", "pipe", "pipe"],
  });
  if (result.error) throw result.error;
  if (result.status !== 0) {
    const detail = inherit ? "" : `\n${(result.stderr || result.stdout || "").trim()}`;
    throw new Error(`${command} ${args.join(" ")} exited with ${result.status}${detail}`);
  }
  return inherit ? "" : result.stdout;
};

/** Reads the JSON output of `npm stage list fallow --json`. */
export const parseStages = (output) => {
  const stages = JSON.parse(output);
  if (!Array.isArray(stages)) throw new Error("npm stage list --json did not return a list");
  return stages;
};

/**
 * Decides on a stage list. `wait` means no stage exists yet. `fail` means a
 * stage exists that this release did not make, or more than one stage exists.
 */
export const checkStages = (stages, version) => {
  if (stages.length === 0) return { state: "wait" };
  if (stages.length > 1) {
    const listed = stages.map((stage) => `${stage.id}@${stage.version}`).join(", ");
    return {
      state: "fail",
      reason: `npm lists ${stages.length} stages of ${PACKAGE} (${listed}); expected one`,
    };
  }
  const [stage] = stages;
  const expected = { packageName: PACKAGE, version, tag: parseReleaseVersion(version).npmTag };
  for (const [field, value] of Object.entries(expected)) {
    if (stage[field] !== value) {
      return {
        state: "fail",
        reason: `the stage ${stage.id} has ${field} '${stage[field]}'; expected '${value}'`,
      };
    }
  }
  if (typeof stage.actor !== "string" || !stage.actor.startsWith(STAGER)) {
    return {
      state: "fail",
      reason: `the stage ${stage.id} was staged by '${stage.actor}'; expected ${STAGER}`,
    };
  }
  // npm checks a new stage before it accepts an approval.
  if (stage.status === "validating") return { state: "wait", reason: "npm still checks the stage" };
  if (stage.status !== "staged") {
    return {
      state: "fail",
      reason: `the stage ${stage.id} has status '${stage.status}'; expected 'staged'`,
    };
  }
  return { state: "ready", id: stage.id };
};

/**
 * Checks that the run is a release dispatch on `main` for this version and
 * commit. Returns an error text, or null when the run matches.
 */
export const checkReleaseRun = (runView, version, commit) => {
  const expected = {
    workflowName: "Release",
    event: "workflow_dispatch",
    headBranch: "main",
    headSha: commit,
    displayTitle: `Release v${version} from ${commit}`,
  };
  for (const [field, value] of Object.entries(expected)) {
    if (runView[field] !== value) return `run ${field} is '${runView[field]}'; expected '${value}'`;
  }
  return null;
};

const sha256 = (path) => createHash("sha256").update(readFileSync(path)).digest("hex");

export const parseArguments = (argv) => {
  const { values } = parseArgs({
    args: argv,
    options: {
      version: { type: "string" },
      run: { type: "string" },
      commit: { type: "string" },
      repo: { type: "string" },
      "wait-minutes": { type: "string", default: "90" },
      "poll-seconds": { type: "string", default: "30" },
      "verify-only": { type: "boolean", default: false },
    },
    strict: true,
  });
  const version = values.version?.replace(/^v/u, "");
  if (!version || !parseReleaseVersion(version)) {
    throw new Error("--version X.Y.Z or X.Y.Z-rc.N is required");
  }
  if (!values.run || !/^\d+$/u.test(values.run)) {
    throw new Error("--run <id> of the release run is required");
  }
  if (!values.commit || !/^[0-9a-f]{40}$/u.test(values.commit)) {
    throw new Error("--commit <full release commit SHA> is required");
  }
  const waitMinutes = Number(values["wait-minutes"]);
  const pollSeconds = Number(values["poll-seconds"]);
  if (!(waitMinutes > 0) || !(pollSeconds > 0)) {
    throw new Error("--wait-minutes and --poll-seconds must be positive numbers");
  }
  return {
    version,
    run: values.run,
    commit: values.commit,
    repo: values.repo ?? null,
    waitMinutes,
    pollSeconds,
    verifyOnly: Boolean(values["verify-only"]),
  };
};

/** Reads the run and requires that it built this version from this commit. */
const verifyReleaseRun = (run, repoArgs, { run: runId, version, commit }) => {
  const view = JSON.parse(
    run("gh", [
      "run",
      "view",
      runId,
      ...repoArgs,
      "--json",
      "workflowName,event,headBranch,headSha,displayTitle",
    ]),
  );
  const problem = checkReleaseRun(view, version, commit);
  if (problem) throw new Error(`${problem}. Pass the run that the dispatch started.`);
};

/** Polls `npm stage list` until a stage exists, then returns the checked stage ID. */
const waitForStage = async ({ version, waitMinutes, pollSeconds }, { run, wait, log, now }) => {
  const deadline = now() + waitMinutes * 60_000;
  let decision = checkStages(
    parseStages(run("npm", ["stage", "list", PACKAGE, "--json"])),
    version,
  );
  while (decision.state === "wait") {
    if (now() >= deadline) {
      throw new Error(
        `no approvable stage of ${PACKAGE}@${version} after ${waitMinutes} min; check the "Publish to npm" job`,
      );
    }
    log(`${decision.reason ?? `No stage of ${PACKAGE} yet`}; checking again in ${pollSeconds} s`);
    await wait(pollSeconds * 1000);
    decision = checkStages(parseStages(run("npm", ["stage", "list", PACKAGE, "--json"])), version);
  }
  if (decision.state === "fail") {
    throw new Error(
      `${decision.reason}. Do not approve. Reject a foreign stage with \`npm stage reject <id>\` and investigate.`,
    );
  }
  return decision.id;
};

/**
 * Downloads the `npm-tarballs` artifact of the release run and returns the
 * built root tarball sha256 digest and pinned platform packages.
 */
const readBuiltTarball = ({ version, releaseRun, repoArgs, workDir }, { run, log }) => {
  const builtDir = join(workDir, "built");
  run("gh", [
    "run",
    "download",
    String(releaseRun),
    ...repoArgs,
    "--name",
    "npm-tarballs",
    "--dir",
    builtDir,
  ]);
  const builtTarball = join(builtDir, "20-cli-root", `${PACKAGE}-${version}.tgz`);
  const digest = sha256(builtTarball);
  log(`Built tarball digest: sha256 ${digest}`);
  const manifest = JSON.parse(run("tar", ["-xzOf", builtTarball, "package/package.json"]));
  return { digest, pinned: Object.entries(manifest.optionalDependencies ?? {}) };
};

/**
 * Requires that the staged tarball has the bytes that the release run built.
 * Returns the digest and the platform packages that the root pins.
 */
const verifyStagedBytes = async (
  { version, releaseRun, stageId, repoArgs, workDir },
  { run, log },
) => {
  const stagedDir = join(workDir, "staged");
  mkdirSync(stagedDir, { recursive: true });
  const { digest: built, pinned } = readBuiltTarball(
    { version, releaseRun, repoArgs, workDir },
    { run, log },
  );
  run("npm", ["stage", "download", stageId], { cwd: stagedDir });
  const staged = sha256(join(stagedDir, `${PACKAGE}-${version}-${stageId}.tgz`));
  if (built !== staged) {
    throw new Error(
      `the staged tarball (sha256 ${staged}) differs from the tarball of run ${releaseRun} (sha256 ${built}). Do not approve. Reject it with \`npm stage reject ${stageId}\` and investigate.`,
    );
  }
  log(`Digest match: sha256 ${built}`);
  return { digest: built, pinned };
};

/** True when `npm whoami` failed because no valid npm CLI session is active. */
const isNpmAuthError = (error) => {
  const message = error instanceof Error ? error.message : String(error);
  return /\b(?:ENEEDAUTH|E401)\b/u.test(message);
};

/**
 * Waits until each platform package that the root pins is public. A tarball
 * of a just-published package can answer 404 for some minutes.
 */
const waitForPinnedPackages = async (
  pinned,
  { status, wait, log, now },
  pollSeconds,
  waitMinutes = PINNED_WAIT_MINUTES,
) => {
  const deadline = now() + waitMinutes * 60_000;
  let absent = pinned;
  for (;;) {
    const codes = await Promise.all(absent.map(([name, v]) => status(tarballUrl(name, v))));
    absent = absent.filter((_, index) => codes[index] !== 200);
    if (absent.length === 0) break;
    const listed = absent.map(([name, v]) => `${name}@${v}`).join(", ");
    if (now() >= deadline) {
      throw new Error(
        `${listed} not public after ${waitMinutes} min. Do not approve yet. Check the "Publish to npm" job log.`,
      );
    }
    log(`Not public yet: ${listed}; checking again in ${pollSeconds} s`);
    await wait(pollSeconds * 1000);
  }
  log(`Pinned packages public: ${pinned.length}`);
};

/** Requires the public version and its SLSA provenance on npm. */
const verifyPublic = (run, version) => {
  const publicVersion = run("npm", ["view", `${PACKAGE}@${version}`, "version"]).trim();
  if (publicVersion !== version) {
    throw new Error(`npm shows ${PACKAGE}@${version} as '${publicVersion}' after the approval`);
  }
  const predicate = run("npm", [
    "view",
    `${PACKAGE}@${version}`,
    "dist.attestations.provenance.predicateType",
  ]).trim();
  if (predicate !== PROVENANCE) {
    throw new Error(`${PACKAGE}@${version} has provenance '${predicate}'; expected ${PROVENANCE}`);
  }
};

/** Reads the current npm dist-tags of the root from `npm dist-tag ls`. */
const readDistTags = (run) =>
  Object.fromEntries(
    run("npm", ["dist-tag", "ls", PACKAGE])
      .trim()
      .split("\n")
      .map((line) => line.split(": ")),
  );

/**
 * Requires that a release candidate can leave `latest` alone, before the
 * approval. Returns the current `latest`, or null for a stable release.
 */
const latestBeforeCandidate = (run, release) => {
  if (!release.prerelease) return null;
  const { latest } = readDistTags(run);
  if (parseReleaseVersion(latest)?.channel !== "stable") {
    throw new Error(
      `the dist-tag latest of ${PACKAGE} is '${latest ?? ""}', which is not a stable release. Do not approve.`,
    );
  }
  return latest;
};

/** Requires that the approval of a release candidate moved only `next`. */
const verifyCandidateTags = (run, release, latestBefore) => {
  if (!release.prerelease) return;
  const { latest, next } = readDistTags(run);
  if (latest !== latestBefore) {
    throw new Error(
      `the approval moved latest from ${latestBefore} to ${latest}. Run \`npm dist-tag add ${PACKAGE}@${latestBefore} latest\` now.`,
    );
  }
  if (next !== release.version) {
    throw new Error(
      `the dist-tag next of ${PACKAGE} is '${next ?? ""}'; expected ${release.version}`,
    );
  }
};

/**
 * Runs the full check and approval. The commands, the timer and the HTTP
 * check are injectable, so the tests do not call npm, gh, or the registry.
 */
export const approveNpmStage = async (
  options,
  {
    run: runner = runCommand,
    wait = sleep,
    status = headStatus,
    log = console.log,
    now = Date.now,
    tempDir = () => mkdtempSync(join(tmpdir(), "fallow-stage-")),
  } = {},
) => {
  const { version, repo } = options;
  const release = parseReleaseVersion(version);
  // A tool version manager can pin an npm without `npm stage` inside the
  // repository, so every npm command runs in the temporary folder.
  const run = (command, args, runOptions = {}) =>
    runner(command, args, command === "npm" ? { cwd: tmpdir(), ...runOptions } : runOptions);
  const repoArgs = repo ? ["--repo", repo] : [];
  let loggedIn = true;
  try {
    run("npm", ["whoami"]);
  } catch (error) {
    if (!isNpmAuthError(error)) {
      throw error;
    }
    if (!options.verifyOnly) {
      throw new Error("not logged in to npm; run `npm login` first", { cause: error });
    }
    loggedIn = false;
  }
  verifyReleaseRun(run, repoArgs, options);
  const releaseRun = options.run;
  log(`Release run: ${releaseRun} (commit ${options.commit})`);

  const stageId = loggedIn ? await waitForStage(options, { run, wait, log, now }) : null;
  if (stageId) log(`Stage: ${stageId} (${PACKAGE}@${version})`);
  const workDir = tempDir();
  let verified;
  try {
    verified = stageId
      ? await verifyStagedBytes({ version, releaseRun, stageId, repoArgs, workDir }, { run, log })
      : readBuiltTarball({ version, releaseRun, repoArgs, workDir }, { run, log });
  } finally {
    rmSync(workDir, { recursive: true, force: true });
  }
  const pinnedWaitMinutes = loggedIn ? PINNED_WAIT_MINUTES : options.waitMinutes;
  await waitForPinnedPackages(
    verified.pinned,
    { status, wait, log, now },
    options.pollSeconds,
    pinnedWaitMinutes,
  );
  const { digest } = verified;

  const latestBefore = latestBeforeCandidate(run, release);

  if (options.verifyOnly) {
    if (stageId) {
      log(
        `Stage ${stageId} (${PACKAGE}@${version}, sha256 ${digest}) is verified. Approve it on ${NPM_WEB_STAGES_URL}`,
      );
    } else {
      log(
        `No npm CLI login. Verified release run ${releaseRun}, built tarball sha256 ${digest}, and ${verified.pinned.length} public platform packages for ${PACKAGE}@${version}. NOT verified: the staged tarball, its tag, and its actor (the stage may not exist yet until "Publish to npm" finishes). Compare the stage on ${NPM_WEB_STAGES_URL} against sha256 ${digest} before approving, or run \`npm login\` and rerun to verify the staged bytes automatically.`,
      );
    }
    return { stageId, releaseRun, digest, stagedVerified: Boolean(stageId), approved: false };
  }

  log("Approving the stage. npm asks for 2FA.");
  run("npm", ["stage", "approve", stageId], { inherit: true });
  verifyPublic(run, version);
  verifyCandidateTags(run, release, latestBefore);
  log(
    `${PACKAGE}@${version} is public with SLSA provenance. Monitor release run ${releaseRun} until it completes.`,
  );
  return { stageId, releaseRun, digest, approved: true };
};

const isMain = () => {
  try {
    return realpathSync(process.argv[1]) === realpathSync(fileURLToPath(import.meta.url));
  } catch {
    return false;
  }
};

if (isMain()) {
  try {
    await approveNpmStage(parseArguments(process.argv.slice(2)));
  } catch (error) {
    console.error(`approve-npm-stage: ${error.message}`);
    process.exitCode = 1;
  }
}
