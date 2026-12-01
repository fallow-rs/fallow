import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync } from "node:fs";
import { resolve } from "node:path";

/**
 * The share of the tracked candidate count that a release-check run may lose.
 * A larger drop usually means that the analyzer stopped reaching part of a
 * fixture, as when a project lost its only entry point.
 */
const MAXIMUM_CANDIDATE_DROP = 0.2;

const REGENERATE =
  "The tracked type-aware corpus evidence no longer matches the analyzer. Run the full `npm run type-aware:corpus` gate from docs/type-aware-analysis.md and commit the regenerated evidence before the release.";

const NAME = /^[A-Za-z0-9_.-]+$/u;
const REF = /^[A-Za-z0-9_.@/-]+$/u;
const COMMIT = /^[0-9a-f]{40}$/u;

const validRepo = (repo) => {
  const parts = String(repo).split("/");
  return parts.length === 2 && parts.every((part) => NAME.test(part) && !/^\.+$/u.test(part));
};

const validRef = (ref) =>
  REF.test(String(ref)) && !String(ref).startsWith("-") && !String(ref).includes("..");

const runGit = (cwd, args) => {
  const result = spawnSync("git", args, { cwd, encoding: "utf8" });
  return { ok: result.status === 0, stderr: String(result.stderr ?? "").trim() };
};

const githubRemote = (project) => `https://github.com/${project.repo}.git`;

const fetchArgs = (ref) =>
  COMMIT.test(ref)
    ? ["fetch", "-q", "--no-tags", "--depth", "1", "origin", ref]
    : ["fetch", "-q", "--no-tags", "--depth", "1", "origin", `refs/tags/${ref}:refs/tags/${ref}`];

const fetchFixture = (project, repoRoot, remoteUrl, fail) => {
  if (!validRepo(project.repo)) fail(`${project.id} has an invalid repo: ${project.repo}`);
  if (!validRef(project.ref)) fail(`${project.id} has an invalid ref: ${project.ref}`);
  const root = resolve(repoRoot, project.fixture);
  const steps = existsSync(resolve(root, ".git"))
    ? []
    : [
        ["init", "-q"],
        ["remote", "add", "origin", remoteUrl(project)],
      ];
  if (steps.length > 0) mkdirSync(root, { recursive: true });
  for (const args of steps) {
    const result = runGit(root, args);
    if (!result.ok) fail(`${project.id} fixture setup failed: ${result.stderr}`);
  }
  if (runGit(root, ["rev-parse", "--verify", "-q", `${project.ref}^{commit}`]).ok) {
    return { id: project.id, fetched: false };
  }
  const fetched = runGit(root, fetchArgs(project.ref));
  if (!fetched.ok) fail(`${project.id} could not fetch ${project.ref}: ${fetched.stderr}`);
  return { id: project.id, fetched: true };
};

/**
 * Clones each missing corpus fixture and fetches its pinned ref with depth 1.
 * A fixture that already holds the ref is left as it is.
 */
export const fetchFixtures = ({ projects, repoRoot, remoteUrl = githubRemote, fail }) =>
  projects.map((project) => fetchFixture(project, repoRoot, remoteUrl, fail));

/** Errors for a candidate count that dropped by more than the allowed share. */
export const candidateCountErrors = ({ candidateCount, trackedCandidateCount }) => {
  const minimum = Math.ceil(trackedCandidateCount * (1 - MAXIMUM_CANDIDATE_DROP));
  if (candidateCount >= minimum) return [];
  return [
    `the corpus has ${candidateCount} candidates, and the tracked evidence has ${trackedCandidateCount}; the release check requires at least ${minimum}`,
  ];
};

const messageOf = (error) => (error instanceof Error ? error.message : String(error));

/**
 * Runs the machine phases of the corpus and checks the result against the
 * tracked evidence and the checked-in reviews. A failure after `prepare`
 * means that the analyzer output moved away from the reviewed evidence, so
 * the message names the regeneration.
 */
export const releaseCheck = async ({ phases, trackedCandidateCount, fail }) => {
  phases.prepare();
  let ledger;
  try {
    await phases.discover();
    await phases.evidence();
    ledger = phases.adjudicate();
  } catch (error) {
    fail(`${messageOf(error)}\n${REGENERATE}`);
  }
  const errors = candidateCountErrors({
    candidateCount: ledger.candidates.length,
    trackedCandidateCount,
  });
  if (errors.length > 0) fail([...errors, REGENERATE].join("\n"));
  return ledger;
};
