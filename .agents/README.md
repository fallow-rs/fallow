# Maintainer agent resources

`.agents/` is the client-neutral source of truth for Fallow's repository
workflows and reviewer guidance.

## Skills

Canonical maintainer workflows live at:

```text
.agents/skills/<skill-name>/SKILL.md
```

Codex and other Agent Skills clients discover this tree directly. Claude
adapters under `.claude/skills/` are generated from it:

```bash
npm run generate:agent-adapters
npm run check:agent-adapters
```

Never edit generated Claude skill copies. Do not require `.codex/skills`,
sibling checkouts, or machine-local symlinks for repository workflows.

Every skill must:

- use matching lowercase kebab-case directory and frontmatter names
- include a trigger-oriented description
- keep procedural instructions concise
- route stable architecture and reference knowledge into indexed `docs/`
- avoid private cloud knowledge and local absolute paths

## Reviewer agents

Canonical reviewer agent definitions live at:

```text
.agents/agents/<agent-name>.md
```

The generator writes two adapters from each definition:

- a Claude agent at `.claude/agents/<agent-name>.md`;
- a Codex custom agent at `.codex/agents/<agent-name>.toml`.

Codex loads custom agents only from `.codex/agents/`. Run the generator the
same way as for skills:

```bash
npm run generate:agent-adapters
npm run check:agent-adapters
```

Never edit generated Claude or Codex agent copies. `.agents/agents/_template.md` is a
starting point for new agents and is not itself emitted as an adapter.

## Runtime-specific configuration

- `AGENTS.md` is the universal repository router.
- `CLAUDE.md` is the thin Claude adapter.
- `.claude/rules/` contains Claude-specific path-scoped constraints.

Runtime adapters may differ in format, but their observable review contract
must remain equivalent and pass the knowledge architecture gate.

## Public end-user skills

This tree is for developing Fallow itself. The released product skill contract
under `npm/fallow/skills/fallow/` is consumed by the separate public
`fallow-skills` repository, which owns portable plugin packaging and additional
end-user workflows.
