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
6. Write a short PR body. Sort open items into the two groups in
   `CONTRIBUTING.md`:
   - Link an issue for needed work that does not fit in this pull request.
   - Put an accepted limit under "Known limits".
   Drop speculative improvement ideas and minor nits with no known need.
   Call a docs change a companion `fallow-docs` PR, not a follow-up.
7. Open a ready PR with a clear conventional title and that body. Report any
   skipped check in the body. After a title edit, do not rerun the failed
   commit-message job. The `edited` event starts a new run with the new title.
