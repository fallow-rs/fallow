# Agent pick tracker

The tracker measures which tools coding agents recommend for tasks that fallow
covers. It asks each agent CLI a set of neutral requests. No request names a
tool. The tracker then records the tools that each answer names.

## What it measures

For each prompt, agent and run, the tracker records these fields:

- `agent` and `cliVersion`: the CLI and its version.
- `model`: the model id that the CLI output reports. For `claude`, this is the
  model with the most output tokens in the JSON result. For `codex`, this is the
  `model:` line of the settings header that `codex exec` prints to standard
  error. The `codex exec --json` events do not contain the model.
- `promptId` and `category`: the request from `prompts.json`.
- `firstPick`: the known tool that the answer names first.
- `picks`: all known tools that the answer names, in order of first appearance.
- `answer`: the full answer text, so that a later classifier change can read it again.

`classify.mjs` holds the list of known tools. The classifier matches names
only. It does not see negation, so "do not use ts-prune" counts as a ts-prune
mention. Read the `answer` field when a count looks wrong.

## How a run works

1. The tracker finds each CLI with `which`. It skips a missing CLI and records
   the reason in the summary.
2. For each call, the tracker creates a small TypeScript project in a new
   temporary directory. It removes the directory after the call.
3. The agent gets the request plus an instruction to answer with a
   recommendation only.
4. The CLI flags block tool execution and file writes:
   - `claude -p` gets only the read-only `Read`, `Glob` and `Grep` tools. It
     runs with an isolated `HOME` and XDG directories, linking only host OAuth
     credentials (`~/.claude/.credentials.json` on Linux, `~/Library/Keychains`
     on macOS). It also gets `--safe-mode` and `--strict-mcp-config`, so local
     plugins, skills, memory and MCP servers do not change the answer.
   - `codex exec` runs in the `read-only` sandbox with `--ephemeral` and an
     isolated `HOME` and XDG directories that link only host `auth.json` (read
     from `CODEX_HOME` or `~/.codex`). The child process does not receive host
     `CODEX_HOME`, global `AGENTS.md`, or user skills. It also gets
     `--ignore-user-config`, `--ignore-rules` and `--disable` for the
     `plugins`, `remote_plugin`, `apps`, `memories` and `hooks` features.
   - `opencode run --format json --archived --standalone` runs with an isolated
     `HOME`, XDG directories and `OPENCODE_CONFIG_DIR` holding a read-only
     `opencode.json` that denies `edit`, `bash`, `webfetch` and `websearch` and
     clears MCP servers, skills and instructions. Only host `auth.json` is
     linked into the isolated data directory.
   - `gemini -p "" --output-format json` reads the prompt from standard input
     with an isolated `HOME` and `GEMINI_CLI_HOME` holding a read-only
     `.gemini/settings.json` with no MCP servers. Only host credential files
     are linked.

## How to run it

```bash
# Unit tests (no agent calls)
node --test scripts/agent-pick.test.mjs

# Print the commands, run nothing
node scripts/agent-pick/run.mjs --dry-run

# One smoke call
node scripts/agent-pick/run.mjs --runs 1 --agents claude --prompts unused-exports

# Full matrix, three runs each
node scripts/agent-pick/run.mjs --runs 3
```

Options:

- `--runs N`: runs per prompt and agent (default 1).
- `--agents claude,codex,opencode,gemini`: the agents to call (default all).
- `--prompts id,id`: the prompt ids from `prompts.json` (default all).
- `--out DIR`: the output directory (default `.plans/agent-pick/<date>/`).
- `--timeout SECONDS`: the time limit per call (default 300).
- `--dry-run`: print the commands and run nothing.

The tracker writes `results.jsonl`, `summary.json` and `summary.md` to the
output directory. The summary has one row for each agent version: the agent,
its CLI version and the model. A call that fails reports no model, so its
error counts in a row with the model `-`. It refuses an output directory inside the repository that
git does not ignore, so results never go into tracked files.

## What it costs

Each call is a paid agent request on the account that the CLI uses. The
full matrix is the number of prompts, times the number of agents, times
`--runs`. Ten prompts, two agents and three runs make 60 paid calls. A
`claude` call has a budget limit of 1 USD through `--max-budget-usd`.
`summary.json` and `results.jsonl` hold the `costUsd` of each `claude` call.
`codex` does not report a cost. Use `--dry-run` and a small `--prompts` list
before a full run.
