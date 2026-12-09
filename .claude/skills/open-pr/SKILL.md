---
name: open-pr
description: Prepare local changes for review with an intentional commit, push, and ready PR for fallow. Use when the user wants to publish work, open a PR, or turn local changes into a reviewable branch.
---
<!-- Generated from .agents/skills. Do not edit. -->

# Open a pull request

Fallow pull requests are ready for review. Open a draft only when the user
asks for a draft, because a draft does not start the review.

1. Review the changed files and confirm the scope.
2. Run the smallest relevant validation for the touched area. Write down each
   check that you did not run.
3. Use a branch name with a conventional prefix, for example `feat/<slug>`,
   `fix/<slug>`, `refactor/<slug>`, `docs/<slug>`, or `chore/<slug>`.
4. Commit with a conventional message and `git commit -S -s` (signature and
   DCO sign-off). Add no AI attribution.
5. Push the branch. GitHub refuses a PR for a branch with no commits; make an
   intentional empty coordination commit before the first push when the
   branch is fresh.
6. Write the PR body to a file and run the CI deferral check on it:
   `PR_BODY="$(cat body.md)" GITHUB_REPOSITORY=fallow-rs/fallow node .github/scripts/check-pr-deferrals.mjs`.
   The check fails a body that defers work without an issue link, for
   example a "Follow-up" or "Not in this change" section. Sort each open
   item into the three groups of `CONTRIBUTING.md`: needed work gets a
   linked issue, an idea goes under "Possible follow-ups", and an accepted
   limit goes under "Known limits". Call a docs change a companion
   fallow-docs PR, not a follow-up.
7. Open a ready PR with a high-signal conventional title and that body.
   Report the checks that you did not run in the body.
   After a later body edit, do not rerun the failed commit-message job:
   the `edited` event starts a new run with the new body.
