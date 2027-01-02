#!/usr/bin/env node

// Rebase one pull request branch on the base branch during a serial merge.
// The script resolves the conflicts that have one mechanical answer (cache
// version constants and generated contract files), stops on any other
// conflict, and then checks that the rebase kept every change and every
// version bump of the branch. When the branch and the base both change a
// generated contract file, the script regenerates the contract files before
// the push.

import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { delimiter, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { branchVersionBumps, normalizeVersionChange } from "./check-version-bumps.mjs";
import { runCliMain } from "./cli-main.mjs";
import { contractSurfacePaths } from "./contract-surfaces.mjs";
import {
  checkRebase,
  fetchShipRefs,
  git,
  manualPushArgs,
  pushCargoEnv,
  run,
  shellCommand,
  shipBranch,
  shipMain,
  worktreeCommand,
} from "./ship-git.mjs";
import {
  formatVersionChange,
  lostVersionChanges,
  versionChanges,
  versionKeys,
} from "./version-constants.mjs";

/**
 * The commands that regenerate the contract files in a fresh worktree. The
 * worktree has no `node_modules`, so the installs run first.
 */
const REGENERATE_COMMANDS = [
  ["pnpm", "install", "--frozen-lockfile"],
  ["pnpm", "--dir", "editors/vscode", "install", "--frozen-lockfile"],
  ["npm", "run", "generate:contracts"],
];

const REGENERATE_SUBJECT = "chore: regenerate the contract files after the rebase";

const USAGE = `Usage: node scripts/ship-rebase.mjs (--pr <number> | --branch <name>) [options]

Rebase a pull request branch on the base branch. Resolve the conflicts
that have one mechanical answer, and stop on any other conflict:
  - A cache version constant (*CACHE_VERSION): take the base value. After
    the rebase, a new commit sets each cache bump of the branch that the
    rebase lost to the base value + 1.
  - A generated contract file: take the base side. The script then stops
    before the push and prints the regeneration steps.

When the branch and the base both change a generated contract file without
a conflict, the generated part of the merged file can be stale. When all
other checks pass, the script then regenerates the contract files in the
worktree and commits the changed files:
  ${REGENERATE_COMMANDS.map(shellCommand).join("\n  ")}
The script stops before the push and prints the manual steps when a step
fails, when a step changes a file that is not a generated file, or when the
branch comes from another repository (a fork).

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
                    this commit (git rebase --onto <base> <commit>).
  --push            Push the result with a lease on the old branch tip
                    when all checks pass.
  --if-needed       Rebase only when a squash merge of the branch is not
                    safe as it is. The rebase runs when the merge into the
                    base conflicts, when the branch and the base both change
                    a generated file, or when the merge loses a version bump
                    of the branch. Otherwise the script prints the merge
                    command for the current head and exits with 0. It has
                    no effect with --upstream.
  -h, --help        Show this help.

The rebase, the checks and the push run in a temporary worktree with a
detached HEAD, so your checkout and every local branch stay as they are.
Your checkout can have changes, and it can be on any branch. Git rerere
is off for the rebase. The pre-push hook of your checkout runs on the push
for same-repository branches; external (fork) branches skip local hooks.
When the checks pass, the script removes the worktree. After a stop or a
failed check, the script keeps the worktree and prints its path and the
next commands.

After the rebase, the script runs these checks:
  - The result is the same as a merge of the branch into the base. A
    rebase drops the changes of a merge commit. A path where the merge
    itself conflicts fails the check only when the branch has merge
    commits. Then compare that path by hand.
  - Each cache version or schema version constant that the branch changed
    still changes.
The merge comparison needs Git 2.38 or later.

With --upstream, the checks compare only the commits after that commit:
  - The tree check merges the branch into the base with that commit as the
    merge base, because the base already holds the squash of the parent.
  - The hunk check compares the hunks of <commit>..<old tip> with the hunks
    of <base>..<new tip>, without context lines. A hunk that the rebase lost
    or changed fails the check, also when the merge has the same result.
    The check leaves out the generated files that took the base side and
    the cache version lines. A failure prints the git range-diff command
    that compares the commits.
  - The version checks use that commit as the old base of the branch.
The merge comparison with --upstream needs Git 2.40 or later.

Exit codes: 0 when the rebase and the checks pass, 1 when the rebase stops
or a check fails, 2 for invalid input or a failed command.`;

/** Generated contract files. A rebase takes the base side; a regeneration fixes them. */
const GENERATED = new Set(contractSurfacePaths());

/** Paths that `from..to` changes. */
const changedPaths = (cwd, from, to) =>
  new Set(
    git(cwd, ["diff", "--name-only", "--no-renames", "-z", from, to])
      .split("\0")
      .filter((path) => path !== ""),
  );

/**
 * The generated files that the branch and the base both change. A text
 * merge of two generated outputs is not always the output of the merged
 * sources.
 */
const bothChangedGenerated = (cwd, { oldBase, oldTip, baseTip }) => {
  const branchPaths = changedPaths(cwd, oldBase, oldTip);
  const basePaths = changedPaths(cwd, oldBase, baseTip);
  return [...GENERATED].filter((path) => branchPaths.has(path) && basePaths.has(path));
};

const CACHE_DECL =
  /^(?<head>\s*(?:pub(?:\([^)]*\))?\s+)?const\s+(?<name>[A-Z0-9_]*CACHE_VERSION)\s*:\s*(?:u8|u16|u32|u64|u128|usize)\s*=\s*)(?<value>\d+)(?<tail>\s*;.*)$/u;

// REBASE_CONFIG sets merge.conflictStyle=merge, so a block has no base part.
const CONFLICT_BLOCK = /^<{7}[^\n]*\n([\s\S]*?)^={7}\n([\s\S]*?)^>{7}[^\n]*\n?/gmu;

/** The cache version names that one side of a block declares, or null. */
const cacheDeclNames = (side) => {
  const names = side
    .split("\n")
    .filter((line) => line.trim() !== "")
    .map((line) => CACHE_DECL.exec(line)?.groups.name ?? null);
  return names.length === 0 || names.includes(null) ? null : names.join(",");
};

/**
 * Resolve each conflict block in which both sides declare the same cache
 * version constants and nothing else: keep the base side. The bump of the
 * branch comes back after the rebase as base value + 1 (`restoreCacheBumps`).
 * Returns the resolved text, or null when a block is not such a block.
 */
export const takeBaseCacheVersions = (text) => {
  let blocks = 0;
  let others = 0;
  const resolved = text.replace(CONFLICT_BLOCK, (block, ours, theirs) => {
    blocks += 1;
    const names = cacheDeclNames(ours);
    if (names === null || names !== cacheDeclNames(theirs)) {
      others += 1;
      return block;
    }
    return ours;
  });
  return blocks > 0 && others === 0 ? resolved : null;
};

const cacheResolution = (cwd, path) => {
  const file = join(cwd, path);
  return path.endsWith(".rs") && existsSync(file)
    ? takeBaseCacheVersions(readFileSync(file, "utf8"))
    : null;
};

const resolvePath = (cwd, path, state) => {
  if (GENERATED.has(path)) {
    // During a rebase, "ours" is the base side.
    git(cwd, ["checkout", "--ours", "--", path]);
    git(cwd, ["add", "--", path]);
    state.generated.add(path);
    return;
  }
  writeFileSync(join(cwd, path), cacheResolution(cwd, path));
  git(cwd, ["add", "--", path]);
  state.cacheFiles.add(path);
};

/**
 * Resolve the conflicts that have one mechanical answer: generated contract
 * files (take the base side) and cache version constants (take the base
 * side). Stop on any other conflict.
 */
const resolveMechanical = (cwd, state) => (paths) => {
  const others = paths.filter(
    (path) => !GENERATED.has(path) && cacheResolution(cwd, path) === null,
  );
  if (others.length > 0) {
    return {
      ok: false,
      reason: `Conflicts outside generated files and cache versions: ${others.join(", ")}`,
    };
  }
  for (const path of paths) {
    resolvePath(cwd, path, state);
  }
  return { ok: true };
};

/**
 * Check that each version constant that the branch changed before the
 * rebase still changes after it. A lost cache bump lets two pull requests
 * ship the same cache version with a different cache format. A lost schema
 * bump does the same for the public output.
 */
const checkVersions = (before, after) => {
  const lost = lostVersionChanges(before, after);
  if (lost.length === 0) {
    return [];
  }
  return [`Version changes that the rebase lost:\n${lost.map(formatVersionChange).join("\n")}`];
};

/** Print the version constants that the rebased branch changes. */
const logVersions = (log, base, changes) =>
  log(
    changes.length === 0
      ? `Version constants: no change against ${base}.`
      : `Version constants against ${base}:\n${changes.map(formatVersionChange).join("\n")}`,
  );

/** True for a `-` or `+` diff line that declares a cache version constant. */
const isCacheVersionDiffLine = (line) => /^[-+]/u.test(line) && CACHE_DECL.test(line.slice(1));

const isCacheBump = ({ name, to }) => name.endsWith("CACHE_VERSION") && /^\d+$/u.test(to ?? "");

/** Set `name` in `file` to its current value + 1. Returns false when it is absent. */
const bumpConstant = (cwd, file, name) => {
  const path = join(cwd, file);
  if (!existsSync(path)) {
    return false;
  }
  const lines = readFileSync(path, "utf8").split("\n");
  const index = lines.findIndex((line) => CACHE_DECL.exec(line)?.groups.name === name);
  if (index === -1) {
    return false;
  }
  const { head, value, tail } = CACHE_DECL.exec(lines[index]).groups;
  lines[index] = `${head}${Number(value) + 1}${tail}`;
  writeFileSync(path, lines.join("\n"));
  return true;
};

const ownVersionBumps = (cwd, { oldBase, baseTip, upstream, oldTip }) => {
  const bumps = branchVersionBumps(cwd, baseTip, oldTip, upstream === null ? [] : [upstream]);
  if (upstream !== null) {
    return bumps;
  }
  const seen = versionKeys(bumps);
  const fromTipDiff = normalizeVersionChanges(versionChanges(cwd, oldBase, oldTip)).filter(
    (change) => change.to !== null && !seen.has(`${change.file}\0${change.name}`),
  );
  return [...bumps, ...fromTipDiff];
};

/**
 * Normalize moved constants to their newest `{ file, name }` entry and combine
 * remove/add pairs from a move so a move without a value change drops out.
 */
const normalizeVersionChanges = (changes) => {
  const merged = new Map();
  for (const raw of changes) {
    const change = normalizeVersionChange(raw);
    const key = `${change.file}\0${change.name}`;
    const existing = merged.get(key);
    merged.set(
      key,
      existing === undefined
        ? change
        : {
            ...change,
            from: existing.from ?? change.from,
            to: existing.to ?? change.to,
          },
    );
  }
  return [...merged.values()].filter(({ from, to }) => from !== to);
};

/**
 * A cache bump of the branch that the rebase lost (the base side won a
 * conflict, or the base made the same bump) gets the base value + 1 in a new
 * commit. Two branches must never ship one cache version with two formats.
 * Returns the bumped `{ file, name }` entries.
 */
const restoreCacheBumps = (
  cwd,
  { oldBase, oldTip, baseTip, upstream, external = false, hooks },
) => {
  const kept = versionKeys(normalizeVersionChanges(versionChanges(cwd, baseTip, "HEAD")));
  const bumped = ownVersionBumps(cwd, { oldBase, baseTip, upstream, oldTip })
    .filter(isCacheBump)
    .filter(({ file, name }) => !kept.has(`${file}\0${name}`))
    .filter(({ file, name }) => bumpConstant(cwd, file, name));
  if (bumped.length > 0) {
    git(cwd, ["add", "--", ...new Set(bumped.map(({ file }) => file))]);
    run(
      "git",
      [
        ...hooks,
        "commit",
        "-s",
        ...(external ? ["--no-verify"] : []),
        "--quiet",
        "-m",
        "chore: bump cache versions above the base branch",
      ],
      {
        cwd,
      },
    );
  }
  return bumped;
};

const formatProblem = (label, lines) =>
  `${label}:\n${lines.map((line) => `    ${line}`).join("\n")}`;

const regenerateSteps = ({ remote, branch, oldTip, worktree, external = false }) => {
  const statusArgs = external
    ? ["-c", "core.hooksPath=/dev/null", "-c", "hook.post-index-change.enabled=false", "status"]
    : ["status"];
  return [
    `The temporary worktree ${worktree} holds the rebased branch. Regenerate there:`,
    ...(external
      ? [
          "  Warning: regeneration runs fork code (scripts, Cargo build scripts, and package.json). Inspect the fork diff first.",
        ]
      : []),
    `  1. ${worktreeCommand(worktree, statusArgs)} must be clean. Then, in that directory:`,
    `     ${REGENERATE_COMMANDS.map(shellCommand).join(" && ")}`,
    external
      ? "  2. Commit the regenerated files with hooks disabled (--no-verify)."
      : "  2. Commit the regenerated files.",
    "  3. Push the worktree HEAD with a lease on the old branch tip:",
    `       ${worktreeCommand(worktree, manualPushArgs({ remote, branch, oldTip, external }))}`,
    "  4. Remove the worktree with the command below.",
  ].join("\n  ");
};

// A push of the result makes the next run compare the pushed result with
// itself, so the other problems must be fixed before the push.
const OTHER_PROBLEMS_FIRST =
  "Fix the other problems first. After a push of the result, the next run cannot find them, because it compares the pushed result with itself.";

/**
 * mise refuses the `mise.toml` of a new directory until the user trusts it,
 * so a `cargo` or `node` shim of mise fails in the temporary worktree. The
 * script regenerates only a branch of the base repository, and the
 * regeneration builds and runs the code of that branch, so a trust of its
 * `mise.toml` gives that code no new access.
 */
const miseTrustEnv = (env, worktree) => ({
  MISE_TRUSTED_CONFIG_PATHS: [env.MISE_TRUSTED_CONFIG_PATHS, worktree]
    .filter((path) => path !== undefined && path !== "")
    .join(delimiter),
});

/**
 * Run one regeneration step. Returns `{ failure, stdout }`, with `failure`
 * null on success. A command that is not installed is a failure too.
 */
const runStep = (cwd, env, step) => {
  const [command, ...args] = step;
  const name = shellCommand(step);
  try {
    const result = run(command, args, { cwd, env, allowFailure: true });
    const output = `${result.stderr}${result.stdout}`.trim();
    return {
      failure: result.status === 0 ? null : `${name} (exit ${result.status})\n${output}`,
      stdout: result.stdout,
    };
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    return { failure: `${name}: ${message}`, stdout: "" };
  }
};

/** The paths that `npm run generate:contracts` reports as regenerated. */
const reportedPaths = (output) =>
  output
    .split("\n")
    .map((line) => /^regenerated: (?<path>\S+)$/u.exec(line.trim())?.groups.path)
    .filter((path) => path !== undefined);

/**
 * Regenerate the contract files in the temporary worktree `cwd` and commit
 * the changed files. A changed path that is not a generated file and that
 * the generator does not report fails the run, because the tree check did
 * not see it. Returns null on success, or the reason of the failure.
 */
const regenerate = (cwd, log, { top, hooks }) => {
  const env = { ...pushCargoEnv(process.env, top), ...miseTrustEnv(process.env, cwd) };
  const owned = new Set(GENERATED);
  for (const step of REGENERATE_COMMANDS) {
    log(`Regeneration: ${shellCommand(step)}`);
    const { failure, stdout } = runStep(cwd, env, step);
    if (failure !== null) {
      return `Regeneration failed: ${failure}`;
    }
    for (const path of reportedPaths(stdout)) {
      owned.add(path);
    }
  }
  git(cwd, ["add", "--all"]);
  const changed = git(cwd, ["diff", "--cached", "--name-only", "-z"])
    .split("\0")
    .filter((path) => path !== "");
  if (changed.length === 0) {
    log("Regeneration: the generated files are up to date.");
    return null;
  }
  const unexpected = changed.filter((path) => !owned.has(path));
  if (unexpected.length > 0) {
    return formatProblem("Regeneration changed files that are not generated files", unexpected);
  }
  const { failure } = runStep(cwd, env, [
    "git",
    ...hooks,
    "commit",
    "-s",
    "--quiet",
    "-m",
    REGENERATE_SUBJECT,
  ]);
  if (failure !== null) {
    return `Regeneration failed: ${failure}`;
  }
  log(
    `Regeneration: a new commit holds the changed files, new head ${git(cwd, ["rev-parse", "HEAD"])}.`,
  );
  return null;
};

/**
 * Generated files that took the base side in a conflict lack the change of
 * the branch. Some of these files also hold authored text that a
 * regeneration does not restore, so the run stops and prints the manual
 * steps. The regeneration steps end with a push, so they are printed only
 * when `alone` is true: when these files are the only problem of the run.
 */
const conflictProblems = (paths, alone, target) =>
  paths.length === 0
    ? []
    : [
        `${formatProblem("Generated files that took the base side and need a regeneration", paths)}\n  ${
          alone ? regenerateSteps(target) : OTHER_PROBLEMS_FIRST
        }`,
      ];

/**
 * Generated files that the branch and the base both change, without a
 * conflict. The text merge keeps the authored text of both sides, but the
 * generated part can be stale. When these files are the only problem of the
 * run, the script regenerates them. It does not run the code of a branch
 * from another repository, for example a fork: then it prints the steps.
 */
const mergedProblems = (cwd, log, paths, { alone, external, target }) => {
  if (paths.length === 0) {
    return [];
  }
  const label = formatProblem(
    "Generated files that both sides change and need a regeneration",
    paths,
  );
  if (!alone) {
    return [`${label}\n  ${OTHER_PROBLEMS_FIRST}`];
  }
  if (external) {
    return [
      `${label}\n  The branch comes from ${target.remote}, so the script does not run its code.\n  ${regenerateSteps(target)}`,
    ];
  }
  const failure = regenerate(cwd, log, target);
  return failure === null ? [] : [`${label}\n  ${failure}\n  ${regenerateSteps(target)}`];
};

/**
 * Run the checks of the rebase result in the temporary worktree `cwd`.
 * Print the report to `log` and return the exit code.
 */
const checkResult = (cwd, log, options, rebased, state) => {
  const { baseTip, newTip } = rebased;
  const versionsAfter = versionChanges(cwd, baseTip, newTip);
  const normalizedAfter = normalizeVersionChanges(versionsAfter);
  logVersions(log, options.base, versionsAfter);
  for (const { file, name } of state.bumped) {
    log(`Cache version: ${file}: ${name} set to the base value + 1 in a new commit.`);
  }
  const generated = [...state.generated].toSorted();
  const merged = bothChangedGenerated(cwd, rebased).filter((path) => !state.generated.has(path));
  return checkRebase(cwd, log, options, rebased, {
    ignored: [...generated, ...state.cacheFiles, ...state.bumped.map(({ file }) => file)],
    // A cache version line takes the base value + 1, so only that line of
    // a cache file can differ from the branch. The regeneration rewrites
    // the generated files that both sides change.
    hunks: { ignored: [...generated, ...merged], dropLine: isCacheVersionDiffLine },
    checks: (tips, treeProblems) => {
      const others = checkVersions(ownVersionBumps(cwd, rebased), normalizedAfter);
      const external = rebased.remote !== options.remote;
      const target = {
        ...tips,
        remote: rebased.remote,
        external,
        top: state.top,
        hooks: state.hooks,
      };
      const alone = treeProblems.length === 0 && others.length === 0;
      const conflicts = conflictProblems(generated, alone, target);
      return [
        ...conflicts,
        ...others,
        ...mergedProblems(cwd, log, merged, {
          alone: alone && conflicts.length === 0,
          external,
          target,
        }),
      ];
    },
    passed: [],
  });
};

// `git merge-tree` exits with 1 when the merge has conflicts.
const MERGE_TREE_CONFLICT_EXIT = 1;

/**
 * The reasons why a squash merge of the old branch tip into the base is not
 * safe without a rebase. An empty list means that the merge has no
 * conflict, keeps each version bump of the branch, and needs no
 * mechanical resolution that the rebase does. The bumps of the branch come
 * from its own commits, because a merge of the base into the branch moves
 * the merge base past an equal bump.
 */
const rebaseReasons = (cwd, { oldBase, oldTip, baseTip }) => {
  const merge = run("git", ["merge-tree", "--write-tree", "--no-messages", baseTip, oldTip], {
    cwd,
    allowFailure: true,
  });
  if (merge.status === MERGE_TREE_CONFLICT_EXIT) {
    return ["The merge into the base has a conflict."];
  }
  if (merge.status !== 0) {
    throw new Error(`git merge-tree failed (exit ${merge.status})\n${merge.stderr.trim()}`);
  }
  const mergeTree = merge.stdout.trim().split("\n")[0];
  const reasons = [];
  const generated = bothChangedGenerated(cwd, { oldBase, oldTip, baseTip });
  if (generated.length > 0) {
    reasons.push(
      formatProblem("Generated files that the branch and the base both change", generated),
    );
  }
  reasons.push(
    ...checkVersions(
      branchVersionBumps(cwd, baseTip, oldTip),
      normalizeVersionChanges(versionChanges(cwd, baseTip, mergeTree)),
    ),
  );
  return reasons;
};

/**
 * With `--if-needed`, report whether the branch can merge without a rebase.
 * Returns 0 when it can, or `null` when the rebase must run.
 */
const skipNeedlessRebase = (cwd, log, options) => {
  if (!options.ifNeeded || options.upstream !== null) {
    return null;
  }
  const refs = fetchShipRefs(cwd, options);
  const reasons = rebaseReasons(cwd, refs);
  if (reasons.length > 0) {
    log(`Rebase needed for ${refs.branch}:\n${reasons.map((reason) => `  ${reason}`).join("\n")}`);
    return null;
  }
  const pr = options.pr ?? "<number>";
  log(
    [
      `No rebase needed: ${refs.branch} merges into ${options.base} without a conflict and keeps each version bump.`,
      "Merge the reviewed head without a rebase:",
      `  gh pr merge ${pr} --auto --squash --match-head-commit ${refs.oldTip} --subject "<conventional subject> (#${pr})"`,
    ].join("\n"),
  );
  return 0;
};

/**
 * Rebase the branch in a temporary worktree and run the checks. Print the
 * report to `log` and return the exit code.
 */
const shipRebase = (cwd, options, log = console.log) => {
  const skipped = skipNeedlessRebase(cwd, log, options);
  if (skipped !== null) {
    return skipped;
  }
  const state = { generated: new Set(), cacheFiles: new Set(), bumped: [], top: cwd, hooks: [] };
  return shipBranch(cwd, log, options, {
    resolveConflicts: (worktree) => resolveMechanical(worktree, state),
    afterRebase: (worktree, refs) => {
      state.hooks = refs.hooks;
      state.bumped = restoreCacheBumps(worktree, refs);
    },
    check: (worktree, rebased) => checkResult(worktree, log, options, rebased, state),
  });
};

if (process.argv[1] !== undefined && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  runCliMain(shipMain(USAGE, shipRebase));
}
