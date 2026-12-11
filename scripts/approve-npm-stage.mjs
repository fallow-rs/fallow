// Release step 11: approve the staged `fallow` npm root in one command.
//
// The release workflow stages the `fallow` root instead of publishing it, and
// the maintainer approves the stage with npm 2FA. Before the approval, this
// script proves that the staged bytes are the tarball that the release run
// built:
//
// 1. It waits until npm lists exactly one stage of `fallow`, at the version.
// 2. It downloads the `npm-tarballs` artifact of the release run and the
//    staged tarball, and requires equal sha256 digests.
// 3. It runs `npm stage approve` with the terminal attached, for the 2FA.
// 4. It requires the public version and its SLSA provenance on npm.
//
// A stage at another version, a second stage, or a digest mismatch stops the
// script before the approval. Reject that stage with `npm stage reject` and
// investigate. See "Publish" step 11 in docs/development/release-procedure.md.
//
// Usage: node scripts/approve-npm-stage.mjs --version <X.Y.Z> [--run <id>]
//        [--wait-minutes 90] [--poll-seconds 30] [--repo owner/name]
// Without --run, the script uses the newest `release.yml` run whose title
// starts with `Release vX.Y.Z from`.

import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdtempSync, readFileSync, realpathSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

const PACKAGE = "fallow";
const PROVENANCE = "https://slsa.dev/provenance/v1";
const VERSION_PATTERN = /^\d+\.\d+\.\d+$/u;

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

/** Reads the `id:` and `version:` lines of `npm stage list` into stage records. */
export const parseStageList = (output) => {
  const stages = [];
  for (const line of output.split("\n")) {
    const id = /^id: (\S+)$/u.exec(line.trim());
    if (id) {
      stages.push({ id: id[1], version: null });
      continue;
    }
    const version = /^version: (\S+)$/u.exec(line.trim());
    if (version && stages.length > 0) stages.at(-1).version = version[1];
  }
  return stages;
};

/**
 * Decides on a stage list. `wait` means no stage exists yet. `fail` means a
 * stage exists that this release did not make, or more than one stage exists.
 */
export const checkStages = (stages, version) => {
  if (stages.length === 0) return { state: "wait" };
  if (stages.length > 1) {
    return {
      state: "fail",
      reason: `npm lists ${stages.length} stages of ${PACKAGE} (${stages.map((s) => `${s.id}@${s.version}`).join(", ")}); expected one`,
    };
  }
  const [stage] = stages;
  if (stage.version !== version) {
    return {
      state: "fail",
      reason: `the stage ${stage.id} has version ${stage.version}; expected ${version}`,
    };
  }
  return { state: "ready", id: stage.id };
};

/** Selects the newest release run of the version from `gh run list` JSON. */
export const selectReleaseRun = (runs, version) => {
  const prefix = `Release v${version} from `;
  const matches = runs
    .filter((run) => run.displayTitle?.startsWith(prefix))
    .toSorted((a, b) => Date.parse(b.createdAt) - Date.parse(a.createdAt));
  return matches[0]?.databaseId ?? null;
};

const sha256 = (path) => createHash("sha256").update(readFileSync(path)).digest("hex");

export const parseArguments = (argv) => {
  const { values } = parseArgs({
    args: argv,
    options: {
      version: { type: "string" },
      run: { type: "string" },
      repo: { type: "string" },
      "wait-minutes": { type: "string", default: "90" },
      "poll-seconds": { type: "string", default: "30" },
    },
    strict: true,
  });
  const version = values.version?.replace(/^v/u, "");
  if (!version || !VERSION_PATTERN.test(version)) {
    throw new Error("--version X.Y.Z is required");
  }
  if (values.run !== undefined && !/^\d+$/u.test(values.run)) {
    throw new Error("--run must be a numeric workflow run ID");
  }
  const waitMinutes = Number(values["wait-minutes"]);
  const pollSeconds = Number(values["poll-seconds"]);
  if (!(waitMinutes > 0) || !(pollSeconds > 0)) {
    throw new Error("--wait-minutes and --poll-seconds must be positive numbers");
  }
  return { version, run: values.run ?? null, repo: values.repo ?? null, waitMinutes, pollSeconds };
};

/**
 * Runs the full check and approval. `run` and `wait` are injectable so the
 * tests do not call npm, gh, or a real timer.
 */
export const approveNpmStage = async (
  { version, run: runId, repo, waitMinutes, pollSeconds },
  {
    run = runCommand,
    wait = sleep,
    log = console.log,
    now = Date.now,
    tempDir = () => mkdtempSync(join(tmpdir(), "fallow-stage-")),
  } = {},
) => {
  const repoArgs = repo ? ["--repo", repo] : [];
  let releaseRun = runId;
  if (!releaseRun) {
    const runs = JSON.parse(
      run("gh", [
        "run",
        "list",
        ...repoArgs,
        "--workflow",
        "release.yml",
        "--limit",
        "20",
        "--json",
        "databaseId,displayTitle,createdAt",
      ]),
    );
    releaseRun = selectReleaseRun(runs, version);
    if (!releaseRun) throw new Error(`no release.yml run found for v${version}; pass --run`);
  }
  log(`Release run: ${releaseRun}`);

  const deadline = now() + waitMinutes * 60_000;
  let decision;
  for (;;) {
    decision = checkStages(parseStageList(run("npm", ["stage", "list", PACKAGE])), version);
    if (decision.state !== "wait") break;
    if (now() >= deadline) {
      throw new Error(
        `no stage of ${PACKAGE}@${version} after ${waitMinutes} min; check the "Publish to npm" job`,
      );
    }
    log(`No stage of ${PACKAGE} yet; checking again in ${pollSeconds} s`);
    await wait(pollSeconds * 1000);
  }
  if (decision.state === "fail") {
    throw new Error(
      `${decision.reason}. Do not approve. Reject a foreign stage with \`npm stage reject <id>\` and investigate.`,
    );
  }
  const stageId = decision.id;
  log(`Stage: ${stageId} (${PACKAGE}@${version})`);

  const builtDir = tempDir();
  const stagedDir = tempDir();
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
  run("npm", ["stage", "download", stageId], { cwd: stagedDir });
  const built = sha256(join(builtDir, "20-cli-root", `${PACKAGE}-${version}.tgz`));
  const staged = sha256(join(stagedDir, `${PACKAGE}-${version}-${stageId}.tgz`));
  if (built !== staged) {
    throw new Error(
      `the staged tarball (sha256 ${staged}) differs from the tarball of run ${releaseRun} (sha256 ${built}). Do not approve. Reject it with \`npm stage reject ${stageId}\` and investigate.`,
    );
  }
  log(`Digest match: sha256 ${built}`);

  log("Approving the stage. npm asks for 2FA.");
  run("npm", ["stage", "approve", stageId], { inherit: true });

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
  log(
    `${PACKAGE}@${version} is public with SLSA provenance. Monitor release run ${releaseRun} until it completes.`,
  );
  return { stageId, releaseRun, digest: built };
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
