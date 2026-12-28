---
name: ship
description: Land completed Fallow work after review, run pre-push parity, monitor merged-commit CI, and leave repositories clean. Use when asked to ship, merge, or move approved work to main.
---
<!-- Generated from .agents/skills. Do not edit. -->

# Ship

For more than one pull request, a stacked branch, or a docs companion pull
request, also follow [the serial merge reference](references/serial-merge.md).

1. Search for a competing pull request before the merge. A contributor can
   open one for a new issue within an hour, also while your branch is in
   review. Run
   `gh pr list --state open --search "<issue number> OR <key terms>"`,
   with the key terms of the change, because a pull request can have no
   link to the issue. When a pull request of another author makes the same
   change, do not merge yours. Report both pull requests to the maintainer
   with a recommendation. A pull request that came first gets the credit:
   recommend to review it and build on it. A pull request of this
   objective does not count.
2. Confirm that the branch and the diff match the reviewed scope.
3. Run `node scripts/ship-rebase.mjs --pr <number> --if-needed --push`, also
   for one pull request. Do not rebase by hand: a failed manual
   `rebase --continue` leaves commits on a detached HEAD. The base branch
   is the base of the pull request, for example `main` or `v4`. The
   script reads it with `gh` and rebases onto `origin/<base branch>`.
   The required checks of the base branch do not require an up-to-date
   branch. With `--if-needed`, the script rebases only when the merge into
   the base branch conflicts, when the branch and the base branch both
   change a generated file, or when the merge loses a version bump of the
   branch. Otherwise it prints the merge command for the current head, and
   no new CI run is necessary. The checks of the pull request then ran
   against an older base branch. A change on the base branch that breaks
   the branch without a text conflict shows only in the merged-commit wait
   and the merged-tree inspection. After a rebase, the script compares the
   result with a merge and checks each version constant.
4. When GitHub rejects a push with a server error (for example HTTP 500
   or `fatal error in commit_refs`) after the pre-push hooks passed,
   retry once with `HK=0 git push`. The hooks already passed for the same
   commits. Then compare `git ls-remote origin <branch>` with the local
   head, because the first push can land in spite of the error.
5. The pre-push hooks run the gates on each push. They skip a Rust gate when
   the push changes no Rust input, or when the gate passed before with the
   same inputs. They do not run `cargo doc`: run it after a change of a doc
   comment. When the head changed
   after the gate run of `review`, run the gates that the new commits
   touch. When the hooks did not run, mirror the `hk.pkl` checks (see
   "Git" in `AGENTS.md`).
   After the last push, run
   `node scripts/gate-receipts.mjs <pushed sha> --markdown` and put its
   output in the pull request text. Replace the output of an older commit.
   Name a local gate as passed only when this output shows `passed`. Write
   each other gate with the result and the reason that the output shows, for
   example "not run". Do not name a gate from memory. A missing receipt does
   not block the merge. To get one, run the gate on the clean commit with
   `hk run pre-push --step <step>`, or run another command with
   `sh scripts/gate-run.sh <command>`. Add `--commands` to show the
   receipts of these commands. Then read each command first, because the pull
   request is public: publish no secret and no private path. See "Gate
   receipts" in `docs/development/quality-gates.md`.
6. Verify that public contracts and generated files are pushed. Merge each
   companion change into the default branch of its repository (for example
   fallow-docs `main`). A pushed feature branch is not enough: the release
   then must merge it. When the merged change touches `npm/fallow/skills`,
   the Skills companion sync workflow opens a `sync-fallow-skills` pull
   request in fallow-skills a few minutes after the merge. Merge that pull
   request. Run `node scripts/sync-skills-companion.mjs --pin <merge commit>`
   by hand only when no such pull request opens, because a hand run next to
   it makes a second pull request with the same content.
   `ship-wait-checks.mjs --commit` names the sync pull request, or gives the
   hand-run command when it finds none.
7. Create signed conventional commits only.
8. Merge with pinned auto-merge after steps 1 to 7. Arm it before any CI
   wait, except in a serial merge (see the serial merge reference). Do not
   keep the merge for a later step of the session: when the session stops,
   an unarmed pull request stays open. Do not wait for the checks in the
   foreground:

   ```bash
   gh pr merge <number> --auto --squash --match-head-commit <reviewed sha> --subject "<type>: <summary> (#<number>)"
   ```

   GitHub merges when the last required check passes. The pin stops the
   merge when someone pushes a commit that you did not review. After each
   own push that you reviewed, run the command again with the new head.
   When all required checks already passed, the same command merges at
   once. `--admin` does not skip a required check, because the branch
   protection of the base branch applies to administrators too. A pull
   request that lands on the base branch after the `--if-needed` run can
   make the same version bump. Git merges two equal edits without a
   conflict, so step 10 checks the version constants of the merge.
9. Monitor the merged commit until required CI completes. Use
   `node scripts/ship-wait-checks.mjs --commit <full sha> --follow <base branch>`.
   `--follow-main` is the same as `--follow main`. Do not give
   `--min-checks`: path filters decide which workflows a push
   starts, so the run count of another push is not the count of this
   commit. The script takes the runs that GitHub created for the commit,
   and stops when all of them are complete for a short time. Dependabot
   update runs do not test the commit, so they do not count. The script
   lists the update runs without a pass. A `CodeQL` run on `main` takes an
   hour or more and is not a required check. The script does not wait for
   it, and lists a pending or cancelled `CodeQL` run as `ANALYSIS`. A
   `CodeQL` run that already failed still counts as a failure. With `--pr`, the
   script waits for each `CodeQL` check. A newer push
   to the base branch cancels the runs of the merged commit. With
   `--follow`, the script then waits for the newest commit of
   `origin/<base branch>` that contains the merged commit, and prints one
   line for each move. On a busy base branch, new pushes can cancel each long run, and the wait can time out with pending
   runs. Then do not start the same wait again. For each workflow without a
   pass, watch its newest in-progress run on a commit that contains the
   merged commit (`gh run watch <run id> --exit-status`). Before you retry a
   failed job, confirm that the branch contains the current base
   (`git merge-base --is-ancestor origin/<base branch> HEAD`). A second identical
   failure is a defect, not a flake: diagnose it instead of a third retry.
   The script compares each failed run with the same workflow on the
   commits before the merged commit. A run that also failed there gets the
   line `FAIL (also on <base branch> <sha>)`. When all failed runs failed before,
   the script stops with exit code 4: the failure does not come from your
   merge, so do not report it as yours. Exit code 1 means that at least
   one failure is new.
10. Inspect the merged tree for conflict markers and generated drift. Then
    run `git diff <reviewed head> <merge commit>`. Then run
    `node scripts/check-version-bumps.mjs --base <merge commit>^ --head <reviewed head>`.
    A failure means that the base branch made the same version bump before
    the merge. Set the constant above the value of the base branch in a
    follow-up pull request.
    A pull request that merged
    after your last rebase shows there, also when it did not conflict. Read
    each hunk in a file that your pull request changed. Such a merge can make
    your code, a comment or a doc wrong without a text conflict. Fix that in
    a follow-up pull request.
11. Return every touched checkout to a clean, synchronized state. Keep
    `.plans/<task>.md`, because `sweep` reads it and deletes it at the end.
12. Run the `sweep` skill as the last step of the objective. Do not wait
    for a prompt from the maintainer, and do not end the turn before it.
13. Start the final report with one status line:
    - `DONE`: every pull request is merged and the merged-commit CI is green.
    - `BLOCKED: <owner>: <next action>`: the work waits on a person or an
      external system.
    - `RUNNING: <what>, expected <time>`: the work continues without the
      maintainer.

    Name a local gate as passed in the report only from the output of
    `node scripts/gate-receipts.mjs <last pushed sha>`. Report each gate
    without a passed receipt as the output shows it. Name a CI result only
    from the output of step 9.

    After the report, mark the thread with `t3_thread_organize` when the
    tool is available: settle a `DONE` thread, snooze a `RUNNING` thread
    until the expected time, and leave a `BLOCKED` thread active.

Each new pull request of the objective, for example a follow-up of step 10,
goes through `review` and `ship` too. Record its URL in `.plans/<task>.md`.

Do not call work complete while required merged-commit workflows are still
running.
