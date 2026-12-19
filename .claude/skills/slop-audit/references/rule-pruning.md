# Rule pruning

`sweep` adds lessons to the rules after each task, and nothing else removes
them. Each rule costs context in every later session, and an incorrect rule
causes incorrect work. Use this pass to remove rules. The maintainer starts
it about once each month.

## Scope

Read `AGENTS.md`, the nested `AGENTS.md` files, `.agents/rules/`,
`.claude/rules/`, the maintainer skills in `.agents/skills/`, and
`docs/development/`. Start with the files that grew most since the last pass.
Do not edit the released skills (`fallow`, `fallow-setup`): they are a public
contract.

## Sort each rule

| Finding | Evidence | Action |
|---|---|---|
| Enforced | Break the rule in a scratch edit. A hook, lint, type, test or CI job rejects it, and its message says what to do | Delete the rule |
| Stale | The path, command, flag or behavior is gone, or the source contradicts the rule | Correct it, or delete it |
| Repeated | Another file states the same rule | Keep the copy of the owner in `docs/development/knowledge-architecture.md`, and link to it where a reader needs it |
| Misplaced | A fact or a catalogue is in a rule or a skill | Move it to the reference document in `docs/` |
| Live | None of the above | Keep it |

A search hit or an old date is not evidence. A rule with no recent violation
can be the reason that there is no violation, so keep it.

## Limits

- Do not delete a rule about security, publication, private data, releases or
  data loss because it looks unused. Delete it only when a check enforces it.
- Do not delete a decision of the maintainer. Report it with a recommendation.
- Do not add a rule in this pass. The total text must become smaller, and a
  moved fact does not count as a reduction.
- Stop after one reviewable pull request. Leave the rest for the next pass.

## Report

List each deleted, corrected and moved rule with its evidence in the pull
request. Give the word count of the scope before and after. When nothing
qualifies, report that and open no pull request.
