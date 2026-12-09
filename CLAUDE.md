# Fallow repository adapter for Claude

@AGENTS.md
@docs/README.md

`AGENTS.md` is the repository contract for every agent host. It holds the
lifecycle, the definition of done, and the publication boundaries.
`docs/README.md` is the documentation index. Use
`docs/development/task-context-map.md` to pick the references for a task.

Claude-specific facts:

- `.claude/skills/` and `.claude/agents/` are generated from `.agents/skills/`
  and `.agents/agents/`. Edit the `.agents/` source, then run
  `npm run generate:agent-adapters`.
- `.claude/rules/` holds short constraints that load when Claude touches a
  matching path.

Run `npm run check:agent-adapters` after a skill or agent change, and
`npm run generate:contracts:check` after a public contract change.
