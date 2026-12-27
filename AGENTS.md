---
name: fallow
description: Rust-native codebase analyzer for TypeScript and JavaScript projects.
agent-usage: Repository guide for Codex and other agents working on Fallow.
---

# Fallow agent guide

This file is the tracked, always-loaded router for Codex. Keep it short. Durable
architecture, validation, and review knowledge belongs under `docs/`, while
repeatable workflows belong under `.agents/skills/`.

## Start here

1. Use [`docs/development/task-context-map.md`](docs/development/task-context-map.md)
   to load only the references required for the task.
2. Use [`docs/README.md`](docs/README.md) when the task context map has no row
   for the task.
3. Load the matching workflow from `.agents/skills/<name>/SKILL.md`.
4. Follow nested `AGENTS.md` files when working in a scoped subsystem.

The shared development references are:

- [`docs/development/repo-map.md`](docs/development/repo-map.md)
- [`docs/development/quality-gates.md`](docs/development/quality-gates.md)
- [`docs/development/review-routing.md`](docs/development/review-routing.md)
- [`docs/development/ai-tooling.md`](docs/development/ai-tooling.md)

Do not rely on `.codex/skills`, sibling checkouts, private symlinks, or
machine-local files. A fresh clone must contain everything required by these
routes.

## Workflow

Fallow's native lifecycle is authoritative:

```text
implement -> panel-review -> review -> ship -> sweep
```

Run an objective from the maintainer through the full lifecycle in one pass.
Do not stop after `implement`, and do not wait for a prompt to ship or sweep.
Use `panel-review` only when the change has design or user-facing decisions.

### Size of a change

Some steps apply to every change: a branch, a pull request, the hooks, the
gates, green CI on the merged commit, a merge, and a clean tree. They protect
`main` and other sessions. The plan file, `panel-review`, and the reviewer
pass catch contract and design errors. A small change does not have these
risks, so it skips those three steps. A small change is one of these:

- a docs-only change;
- a config-only change;
- a mechanical change in one file, for example a rename or a typo fix.

A change to runtime behavior, a public contract, a CI workflow, a skill, or
more than one crate is not small. Say in the report which steps a small
change skipped.

A small change has no plan file, so its final report lists each pull request
and each issue of the objective. `review` and `sweep` read the plan file when
it exists, else that list in the session report.

An objective is done only when all of these are true:

- every pull request of the objective is merged to `main`, and the CI of the
  merged commit is complete and green (armed auto-merge is not enough);
- every companion pull request is merged to the default branch of its
  repository;
- every needed follow-up that the work found is fixed, or has a GitHub issue
  that the final report links (for a repository outside `fallow-rs`, a draft
  issue in the final report). Drop speculative ideas and minor nits with no
  known need instead of recording them;
- the touched branches and worktrees are clean.

A note in `.plans/`, in `/tmp`, or in the chat report does not track a
follow-up. An open pull request is not done. This is also true while CI runs.
When a merge is blocked, report the pull request, the blocker, and the next
action. Three stops are not blocks: a draft or no-merge request from the
maintainer, a maintainer step that a documented procedure requires (for
example the npm approval of a release), and an open decision for the
maintainer, reported with a recommended answer.

Ask each open decision as a multiple-choice question with the question tool
of the client (`AskUserQuestion` in Claude Code). Give 2 to 4 options, each
with one line about its effect. Put the recommended option first and mark it
as recommended. Ask all open decisions in one round. When the client has no
question tool, write each question with lettered options.

Use the corresponding tracked skills under `.agents/skills/`. Codex consumes
that canonical tree directly. Claude adapters under `.claude/skills/` are
generated and must pass `npm run check:agent-adapters`.

Before editing, check the current branch and worktree. Other agents may be
working in the same checkout. When an edit fails or a file looks different,
another session changed it: read it again and keep that change. Keep changes
narrowly scoped, and never revert unrelated work.

## Architecture

The analysis pipeline is:

```text
config -> discovery -> extract -> resolve -> graph -> analyze -> output
```

Use [`docs/development/repo-map.md`](docs/development/repo-map.md) for crate
ownership and high-value paths. Important invariants:

- Fallow performs syntactic analysis with Oxc, without the TypeScript compiler.
- Use `FxHashMap` and `FxHashSet` instead of the standard hash collections.
  They hash faster, and `.clippy.toml` rejects the standard types.
- Re-export chains and workspaces are first-class graph concerns.
- JSON, SARIF, CodeClimate, LSP, MCP, and editor output are public contracts.
- LSP and MCP should remain thin integration layers over shared analysis.

## Running fallow in this repository

- Run the local build (`cargo run --bin fallow --`), not an installed `fallow`.
  The Claude Bash guard hook refuses an installed binary on this checkout. It
  permits a saved build that you run by its path.
- Pass `--format json --quiet` and read flags from `fallow <command> --help`.
- In every format, a failed analysis gate exits 1 (`security --gate` exits 8).
  Use `--report-only` to keep findings and verdicts without enforcing gates.
  An incomplete required comparison exits 2 even when a report is available.
- Apply a fix only after a `fix --dry-run` preview and an approval of that
  preview. In a non-interactive process, pass the saved JSON preview to
  `fix --plan <FILE>`.
- The released skill `npm/fallow/skills/fallow/SKILL.md` holds the full agent
  CLI contract: fix previews, exit codes, and `gate_outcomes`.

## Validation

Run the smallest relevant checks first. The canonical repository commands are:

```bash
npm run verify:fast
npm run verify:full
```

See [`docs/development/quality-gates.md`](docs/development/quality-gates.md) for
the underlying commands, focused checks, and hook parity. Codex does not execute
Claude hooks automatically.

Any bug fix needs:

1. a minimal reproduction that fails without the fix,
2. validation against a real user project or public fixture,
3. the relevant full suite.

Proof of a fix is not automatically a permanent CI test. Commit a new test
only when it clears the keep bar in
[`docs/development/quality-gates.md`](docs/development/quality-gates.md#test-evidence).
Zero new tests is valid when ephemeral proof covers a narrow fix and existing
tests keep coverage intact.

If a step cannot be run, state that explicitly instead of presenting partial
evidence as complete.

## Write for the reader

Write code comments, docs, commit messages, PR text, and changelog entries
for a reader who did not see the session. Do not put the conversation, the
prompt, discarded attempts, or the edit history into them. Describe the code
as it is now. For a regression, state what breaks without the code, and link
the issue. `scripts/check-comment-quality.mjs` blocks narration and history
comments in commits, CI, and Claude edits.

Before you open or update a pull request, read each changed comment, doc,
commit message, and PR text as a reader with no access to the session.
Remove each reference to the session. Explain each term that a new reader
does not know.

## Knowledge and publication boundaries

- This repository owns open-source maintainer knowledge and public product
  contracts.
- `fallow-docs` owns authored public user documentation.
- This repository owns the released Fallow skill contract.
- `fallow-skills` consumes that contract and owns portable plugin packaging
  plus additional public end-user skills.
- Private repositories may consume pinned public artifacts and contracts.
- Never automate copying private prose into this repository or another public
  artifact. Public promotion is a deliberate, reviewed rewrite.
- Never publish output from private or client projects. Use generic examples.

The complete ownership and synchronization model is documented in
[`docs/development/knowledge-architecture.md`](docs/development/knowledge-architecture.md).

## Git

- Use conventional commit prefixes.
- Sign commits with `git commit -S -s`. The `-s` flag adds the DCO sign-off that CI requires.
- Do not add AI attribution or `Co-Authored-By` trailers.
- Before committing, verify `git status` and the exact staged paths.
- Mirror the `hk.pkl` pre-commit and pre-push checks when hooks did
  not run.
