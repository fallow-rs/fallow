# Serial merge of many pull requests

Use this reference when you ship more than one pull request, a stacked
branch, or a docs companion pull request. The steps of the ship skill still
apply to each pull request. The base branch is the base of the pull
request, for example `main` or `v4`. The scripts read it with `gh`.

A pull request adds its changelog entries as a file in `changelog.d/`, so
merges do not conflict in the changelog. Use these scripts for each pull
request, one at a time:

1. Rebase the branch when necessary:
   `node scripts/ship-rebase.mjs --pr <number> --if-needed --push`. When
   the script reports "No rebase needed", do step 2 for the current head
   and then step 3. Otherwise the
   script resolves the conflicts that have one mechanical answer and
   stops on any other conflict:
   - A `*CACHE_VERSION` constant: it takes the value of the base branch. After the
     rebase, a new commit sets each cache bump of the branch that the
     rebase lost to the value of the base branch + 1.
   - A generated contract file: it takes the side of the base branch. Then it does
     not push and prints the regeneration steps for the kept worktree.

   When the branch and the base branch both change a generated contract file
   without a conflict, the generated part of the merged file can be stale.
   After the other checks pass, the script runs the installs and
   `npm run generate:contracts` in the worktree. It commits the changed
   files before the push. The script does not push and prints the manual
   steps in these cases:
   - A step fails.
   - A step changes a file that is not a generated file.
   - The branch comes from a fork. The script does not run the code of a
     fork.

   Git rerere is off for the rebase. The script pushes only when these
   checks pass:
   - The result is the same as a merge of the branch into the base branch. A
     rebase drops the changes that a merge commit of the branch made, so
     this check finds them. At a path where the merge itself conflicts,
     the check has no reference. That path fails the check only when the
     branch has merge commits. Then compare the path by hand. The failure
     does not always mean a lost change.
   - Each version bump of the branch is still a change against the base branch.
     This covers each `*SCHEMA_VERSION` constant, for example
     `CHECK_SCHEMA_VERSION`, and each `*CACHE_VERSION` constant that the
     script could not bump again (a string value or a moved constant).

   A stacked branch still holds the original commits of its parent branch.
   After a squash merge of the parent, a plain rebase replays those commits
   on the squash, and they conflict. Do not run `git rebase --onto` by
   hand: a manual resolution with `git checkout --ours` on a whole file
   drops each hunk of the branch in that file, also a hunk without a
   conflict. Give the old tip of the parent branch to the script instead:

   ```bash
   node scripts/ship-rebase.mjs --pr <number> --upstream <old parent tip> --push
   ```

   The old parent tip is the last commit of the parent branch in the
   history of the stacked branch. The script then runs
   `git rebase --onto <base> <old parent tip>` and replays only the own
   commits of the branch. The checks change in this way:
   - The tree check merges the branch into the base branch with the old parent tip
     as the merge base, because the base branch already holds the squash of the
     parent.
   - The hunk check compares the hunks of `<old parent tip>..<old tip>`
     with the hunks of `<base>..<new tip>`, without context lines. A lost
     or changed hunk fails the check, also when the merge comparison
     passes. The check leaves out the generated files that took the side of
     the base branch and the cache version lines. A failure prints the
     `git range-diff` command that compares the commits.
   - The version checks use the old parent tip as the old base. The cache
     version handling is the same: a lost cache bump gets the value of
     the base branch + 1.

   The option needs Git 2.40 or later.
2. Wait for CI. The rebase script prints the wait command after the push.
   Set `--head` to the pushed tip. Right after a push, GitHub can still
   report the checks of the old head, so the script warns when `--head` is
   absent. Set `--min-checks` to the check count of a recent complete run.
   Without `--min-checks`, the count is 1, and the checks must stay
   complete and unchanged for 2 minutes before the wait passes. A set of
   checks without a passed check never passes. The dependabot-auto-merge
   workflow skips at once on each pull request, before `ci.yml` starts its
   jobs. Such a set ends after 10 minutes with exit code 0 and the line
   "no check passed". Then look at the checks before you merge.

   ```bash
   node scripts/ship-wait-checks.mjs --pr <number> --head <full sha> --min-checks <count>
   ```

   GitHub starts no `pull_request` workflow for a pull request that
   conflicts with its base. The script then stops with exit code 3.
   Update the branch, push, and wait again.

   GitHub does not start the workflows of some pull requests from a fork
   until a maintainer approves them. Pinned auto-merge then never merges,
   and the few checks that ran can look complete. The script stops with
   exit code 5 and lists each run. Read all of the code of the pull request
   first, because the approved runs execute it. Then approve each listed
   run with `gh api -X POST repos/<owner>/<repo>/actions/runs/<run id>/approve`,
   and wait again. Each new push of the fork needs a new approval.

   The script compares each failed check with the same check name on the
   newest completed run of the base branch. A check that also fails on the base branch gets
   the line `FAIL (also on <base branch> <sha>)`. When all failed checks also fail
   on the base branch, the script stops with exit code 4. The failure does not come
   from the pull request, so do not stop as blocked. Wait for the fix on
   the base branch, merge the base branch into the branch, push, and wait again. Exit code 1
   means that at least one failure is new on the pull request.

3. Merge with pinned auto-merge (the merge step of the ship skill). Wait until the merge
   is on the base branch before you run step 1 for the next pull request. The
   `--if-needed` check reads the base branch at the time of the run, so it cannot
   see a merge that lands after it.

For a companion pull request in fallow-rs/docs, run
`node <fallow>/scripts/ship-docs-rebase.mjs --pr <number> --push` in a
docs checkout. The script regenerates `public-content-manifest.json` for
each commit that conflicts on it. The manifest generator reads the
directory. The rebase runs in a fresh worktree, so untracked files of the
checkout do not get into the manifest. The script runs the same merge
comparison outside that file. Then add `--repo fallow-rs/docs` to the
pull request wait command. For the merged docs commit, run
`node <fallow>/scripts/ship-wait-checks.mjs --commit <full sha> --follow-main`
in a docs checkout, without `--repo` and without `--min-checks` (path
filters decide which workflows a push starts). `--follow-main` reads `origin/main`
of the working directory, so the script refuses it together with `--repo`.

The rebase scripts do not change the checkout where they run. They add a
temporary worktree with a detached HEAD, and the rebase, the checks and
the push run there. The checkout can be on any branch and can have
changes. The pre-push hook of the checkout runs on the push. When the
checks pass, the script removes the worktree. After a stop, a failed
check or a failed push, the script keeps the worktree and prints its
path and the next commands:

- After a conflict, the rebase stays in progress in the worktree.
  Resolve it there and run `git -C <worktree> rebase --continue`, or run
  `git -C <worktree> rebase --abort`.
- If a check fails, the script does not push.
- To discard the worktree, run the printed
  `git -C <checkout> worktree remove --force <worktree>` command.

Each script prints its options and exit codes with `--help`.
