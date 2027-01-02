#!/usr/bin/env node

// Rebase one pull request branch of the public documentation repository
// (fallow-rs/docs) during a serial merge. Every content change updates
// public-content-manifest.json, so that file is the expected conflict. The
// script regenerates it for each commit that conflicts on it and stops on
// any other conflict. Run it from a checkout of the documentation repository.

import { existsSync } from "node:fs";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { runCliMain } from "./cli-main.mjs";
import { checkRebase, git, run, shipBranch, shipMain } from "./ship-git.mjs";

const MANIFEST = "public-content-manifest.json";
const GENERATOR = "scripts/public-content.mjs";
// The docs pull request runs its checks in fallow-rs/docs, and the wait
// script lives next to this script in the fallow repository.
const DOCS_WAIT_CHECKS = {
  script: fileURLToPath(new URL("./ship-wait-checks.mjs", import.meta.url)),
  repo: "fallow-rs/docs",
};

const USAGE = `Usage: node <fallow>/scripts/ship-docs-rebase.mjs (--pr <number> | --branch <name>) [options]

Run from a checkout of fallow-rs/docs. Rebase a pull request branch on the
base branch. Regenerate ${MANIFEST} for each commit that conflicts on it.
Stop on any other conflict.

The rebase, the checks and the push run in a temporary worktree with a
detached HEAD, so your checkout and every local branch stay as they are.
The manifest generator reads the directory. The fresh worktree has no
untracked or ignored files, so a draft page of your checkout does not get
into the manifest. The generator and the tests use only Node built-ins,
so the worktree needs no npm install.

Options:
  --pr <number>     Read the head branch and the base branch of this pull
                    request with gh.
  --branch <name>   The branch name on the remote.
  --base <ref>      The ref to rebase onto. The default with --pr is
                    <remote>/<base branch of the pull request>. The
                    default with --branch is <remote>/main.
  --remote <name>   The trusted remote of the base repository (default:
                    origin). Use --head-remote for forks.
  --head-remote <remote>
                    The remote or URL that holds the branch, when it is not
                    --remote. With --pr, a pull request from a fork that
                    allows maintainer edits sets it to the fork.
  --upstream <commit>
                    The old tip of the parent branch of a stacked branch.
                    Use it after the parent pull request merged with a
                    squash. The script then rebases only the commits after
                    this commit, and the checks compare only those commits.
                    This option needs Git 2.40 or later.
  --push            Push the result with a lease on the old branch tip
                    when all checks pass.
  -h, --help        Show this help.

Git rerere is off for the rebase. The pre-push hook of your checkout runs
on the push for same-repository branches. External (fork) branches skip
local hooks and fork scripts. When the checks pass, the script removes the
worktree. After a stop or a failed check, the script keeps the worktree and
prints its path and the next commands.

After the rebase, the script checks that the result
is the same as a merge of the branch into the base outside ${MANIFEST}.
A rebase drops the changes of a merge commit. A path where the merge
itself conflicts fails the check only when the branch has merge commits.
Then compare that path by hand. The script also runs
\`node ${GENERATOR} --check\` and \`npm test\`. The merge comparison needs
Git 2.38 or later.

Exit codes: 0 when the rebase and the checks pass, 1 when the rebase stops
or a check fails, 2 for invalid input or a failed command.`;

const regenerateManifest =
  (cwd, { external, remote }) =>
  (paths) => {
    const others = paths.filter((path) => path !== MANIFEST);
    if (others.length > 0) {
      return { ok: false, reason: `Conflicts outside ${MANIFEST}: ${others.join(", ")}` };
    }
    if (external) {
      return {
        ok: false,
        reason:
          `Conflicts on ${MANIFEST} in external branch from ${remote}. ` +
          `Refusing to execute fork ${GENERATOR}; inspect the worktree and regenerate manually.`,
      };
    }
    // The generator writes the whole file from the content files, so it does
    // not read the conflict markers. A failure stops the rebase, so the report
    // says that the rebase is still in progress.
    const result = run("node", [GENERATOR, "--write"], { cwd, allowFailure: true });
    if (result.status !== 0) {
      const output = `${result.stdout}${result.stderr}`.trim();
      return {
        ok: false,
        reason: `node ${GENERATOR} --write failed (exit ${result.status})\n${output}`,
      };
    }
    git(cwd, ["add", "--", MANIFEST]);
    return { ok: true };
  };

const CHECKS = [
  { label: `node ${GENERATOR} --check`, command: "node", args: [GENERATOR, "--check"] },
  { label: "npm test", command: "npm", args: ["test"] },
];

/** Run one check in `cwd`. Returns `[]` when it passes, or one problem. */
const runCheck =
  (cwd) =>
  ({ label, command, args }) => {
    const result = run(command, args, { cwd, allowFailure: true });
    if (result.status === 0) {
      return [];
    }
    return [`${label} (exit ${result.status})\n${`${result.stdout}${result.stderr}`.trim()}`];
  };

/**
 * Rebase the documentation branch in a temporary worktree and run the
 * checks of that repository. Print the report to `log` and return the exit
 * code.
 */
const shipDocsRebase = (cwd, options, log = console.log) => {
  if (options.ifNeeded) {
    throw new Error("--if-needed applies to ship-rebase.mjs only. Run this script without it.");
  }
  if (!existsSync(join(cwd, GENERATOR))) {
    throw new Error(`${cwd} has no ${GENERATOR}. Run this script in a fallow-rs/docs checkout.`);
  }
  // The generator writes the manifest from the files in the directory. The
  // fresh worktree holds only the files of the branch, so no untracked page
  // gets into the manifest of the pushed commits.
  return shipBranch(cwd, log, options, {
    resolveConflicts: regenerateManifest,
    afterRebase: () => {},
    waitChecks: DOCS_WAIT_CHECKS,
    // For trusted branches, the generator check covers the manifest, so the
    // tree check leaves it out. For external branches, skip fork scripts and
    // validate the full tree including the manifest.
    check: (worktree, rebased) => {
      const external = rebased.remote !== options.remote;
      return checkRebase(worktree, log, options, rebased, {
        ignored: external ? [] : [MANIFEST],
        checks: external ? () => [] : () => CHECKS.flatMap(runCheck(worktree)),
        passed: external
          ? [
              "External branch: skipped fork scripts/public-content.mjs --check and npm test; CI validates the fork.",
            ]
          : [`Checks passed: ${CHECKS.map(({ label }) => label).join(", ")}.`],
      });
    },
  });
};

if (process.argv[1] !== undefined && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  runCliMain(shipMain(USAGE, shipDocsRebase));
}
