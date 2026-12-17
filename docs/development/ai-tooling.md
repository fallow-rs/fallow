# AI tooling

Fallow supports multiple agent hosts through one canonical knowledge model.

## Canonical layers

- `AGENTS.md` is the compact host-neutral router (consumed by Codex, OpenCode, Gemini CLI, Antigravity, Grok Build, GitHub Copilot, and other Agent Skills hosts).
- `CLAUDE.md` is the compact Claude router.
- `docs/` contains durable, host-neutral knowledge.
- `.agents/skills/<name>/SKILL.md` contains the authored maintainer workflow, consumed directly by Codex and every other Agent Skills host.
- `.claude/skills/<name>/SKILL.md` is a generated Claude adapter.
- `.agents/agents/<name>.md` contains the authored reviewer agent definitions.
- `.claude/agents/<name>.md` is a generated Claude adapter.
- `.codex/agents/<name>.toml` is a generated Codex custom agent.
- `.agents/rules/` contains shared review constraints and routes loaded by skills.
- `.claude/rules/` contains curated, short Claude constraints and routes.
  Both rule trees are classified and checked by the knowledge manifest.
- `docs/reference/` contains durable implementation detail extracted from
  runtime rules.
- Nested `AGENTS.md` files add subsystem-specific instructions.

Codex, OpenCode, Gemini CLI, Antigravity, Grok Build, and GitHub Copilot read
`.agents/skills` directly. Generated adapters exist only for surfaces that a
host does not discover from `.agents/`: `.claude/skills`, `.claude/agents`, and
`.codex/agents/*.toml`. Codex loads custom agents only from
`.codex/agents/*.toml`, so the generator writes one TOML file for each agent
in `.agents/agents`. The TOML file has the `name`, `description`, and
`developer_instructions` keys. The Claude `tools` and `model` keys have no
Codex equivalent, so a Codex agent uses the settings of the parent session.
There is no `.codex/skills` source and no sibling-checkout dependency.

## Adapter contract

Run:

```bash
npm run generate:agent-adapters
npm run check:agent-adapters
```

The generator owns the Claude and Codex adapter bytes and marks them as
generated.
Hand-edit the canonical `.agents/skills` or `.agents/agents` source, regenerate,
then commit both surfaces. CI runs check mode and rejects drift.

The generator writes expected adapter destinations from canonical sources,
whether or not Git tracks those destinations. For generated files under
`.claude` or `.codex` that no longer have a canonical source, tracked status controls
cleanup. Check mode reports untracked stale files, and generate mode leaves
them alone. These files may belong to a local host installation.

A generated marker does not prove that a file belongs to the repository.
A directory copied from a released skill contract has the same marker.
When Git cannot determine ownership, the generator treats every marked file
as repository content.

Do not hand-maintain equivalent Claude and Codex workflow prose. Host-specific
frontmatter or discovery metadata belongs in the generator.

## Released Fallow skill mirror

Each directory under `npm/fallow/skills/` with a `SKILL.md` is a released
skill: `fallow` for analysis and `fallow-setup` for tooling setup. Together they
are the released skill contract. The maintainer copy under
`.agents/skills/<name>/` is not authored. The same generator copies `SKILL.md`
and every file under `references/` from each released tree, byte for byte, and
removes a reference that only the maintainer copy has. Host interface files
such as `agents/openai.yaml` stay in the released tree.

- Edit the released tree, then run `npm run generate:agent-adapters`. The run
  refreshes `.agents/skills/<name>/` and then its Claude adapter.
- The generator stops, and writes nothing, when a maintainer copy has an
  uncommitted edit that its released file does not have. It names the released
  file that should take the edit.
- A new released skill also needs an entry in `SKILLS` in
  `crates/api/build/embed_skills.rs` and in `RELEASED_SKILLS` in
  `crates/cli/src/agent_install/skill.rs`. `scripts/repository-policy.test.mjs`
  fails when the three lists differ.
- `npm run generate:contracts` writes the generated tables into the released
  tree only. It then runs the same mirror, so the maintainer copy has one
  writer.
- `npm run check:agent-adapters` fails when the two copies differ.

## Curated agent-doc cells

`scripts/generate-agent-docs.mjs` regenerates the tables in the published
fallow skill tree from the `fallow schema` capability manifest. Identity columns
regenerate on every run. Curated columns (command `Purpose` and `Key Flags`,
the `Description` on issue types, MCP tools and MCP resources, and the
dead-code filter `Issue Type`) are hand-owned: an existing cell is preserved
verbatim and only a new row is seeded from the manifest.

The `Description` of a CLI flag is not curated. The generator writes it from
the long help of the flag (`long_description` in `fallow schema`), or from the
short help when the flag has no long help. To change a flag description, edit
the doc comment of the flag in `crates/cli/src`. Put a detail that is too long
for `-h` in a second paragraph: clap shows it only in `--help`.

A preserved cell can become stale when the manifest text changes.
`scripts/agent-doc-curated-seeds.json` records the seed each curated cell was
last accepted against. It lives beside the generator, outside the vendored
skill tree, so the gate never modifies the published skills.

- `npm run generate:contracts:check` fails when a recorded seed no longer
  matches. It names the cell as `section / row / column` and prints both the
  recorded and the current seed.
- `npm run generate:contracts` re-records the seeds, so accepting a moved seed
  is one command.

A drifted seed is a prompt to review, not an automatic rewrite. Read the
published cell, correct the prose when it no longer holds, then re-record.

## Released skill behavioral evals

`scripts/skill-eval.mjs` evaluates the released `fallow` and `fallow-setup`
skills in isolated temporary TypeScript and Git workspaces. A `PATH` shim
records every `fallow` invocation as JSONL and blocks interactive or
host-mutating calls (`watch`, `telemetry enable`, `feedback --yes`, and
unplanned `mutation`; `mutation --plan` and `mutation inspect` stay allowed).
Deterministic graders verify runner exit status, command traces, valid JSON
payloads, read-only workspace snapshots, and output-derived facts.

- `npm run check:skill-evals` verifies every case's reference sequence and
  negative controls offline against the built `fallow` binary.
- `node scripts/skill-eval.mjs --runner codex --compare --format markdown`
  (or `--runner claude`, `--runner opencode`, `--runner gemini`, or `--runner command --runner-cmd <cmd>`) runs each
  case without the skill (`baseline`) and with an isolated copy of the released
  skill (`treatment`), then reports pass-rate and safety deltas.

## Fresh-clone contract

A clean checkout must provide:

- both root routers,
- every routed durable reference,
- canonical skills,
- generated adapters,
- non-mutating validation commands.

The repository validator checks that routes and indexed documents exist and are
tracked. Agent discovery must never depend on ignored paths, local symlinks,
private mounts, or another checkout.

## Context discipline

Start with [the task context map](task-context-map.md). Read only the references
and skill relevant to the current task. Do not load large catalogues into every
session.

When stable knowledge emerges from a workflow, promote it into `docs/` and link
it from a task route. Keep incident detail and temporary plans out of the
always-loaded routers.
