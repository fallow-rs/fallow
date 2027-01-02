# `agent`: One-Pass Agent Onboarding

Wires fallow into the coding-agent harnesses a project uses. `install` detects Claude Code, Codex, Grok Build (formerly Cursor), OpenCode, Gemini CLI, and GitHub Copilot from the project (`.claude/`, `CLAUDE.md`, `.mcp.json`, `.codex/`, `.cursor/`, `.grok/`, `opencode.json`, `opencode.jsonc`, `.opencode/`, `.gemini/`, `GEMINI.md`, `.github/copilot-instructions.md`, `.github/skills/`; `AGENTS.md` is not a signal because every harness and fallow itself write or read it), the home directory (`~/.claude`, `$CODEX_HOME` or `~/.codex`, `~/.cursor`, `~/.grok`, `$XDG_CONFIG_HOME/opencode` or `~/.config/opencode`, `~/.gemini`, `$COPILOT_HOME` or `~/.copilot`), and the session environment (`CLAUDECODE`, `CODEX_THREAD_ID`, `CURSOR_AGENT`, `OPENCODE`, `GEMINI_CLI`, `COPILOT_CLI`), or takes `--harness`. When nothing is detected only harness-neutral files are written (`AGENTS.md`, `.agents/skills/fallow`, and `.agents/skills/fallow-setup`).

In a Copilot-only project (with `.github/copilot-instructions.md` or `.github/skills/` and neither `.claude/` nor `CLAUDE.md`), a shared `.mcp.json` does not trigger Claude Code detection.

Steps per harness:

| Step | Claude Code | Codex | Grok Build | OpenCode | Gemini CLI | GitHub Copilot |
|---|---|---|---|---|---|---|
| `guide` | `AGENTS.md` guide; `CLAUDE.md` gains an `@AGENTS.md` import (created when absent, appended as a marked block otherwise) | `AGENTS.md` guide | `AGENTS.md` guide | `AGENTS.md` guide | `AGENTS.md` guide; `GEMINI.md` gains an `@AGENTS.md` import | `AGENTS.md` guide |
| `skill` | `.claude/skills/fallow/` and `.claude/skills/fallow-setup/` | `.agents/skills/fallow/` and `.agents/skills/fallow-setup/` | Both skills in `.agents/skills/` for the Agents Window and `.grok/skills/` for the terminal | `.agents/skills/fallow/` and `.agents/skills/fallow-setup/` | `.agents/skills/fallow/` and `.agents/skills/fallow-setup/` | `.agents/skills/fallow/` and `.agents/skills/fallow-setup/` |
| `mcp` | `mcpServers.fallow` in `.mcp.json` (`--approve` also lists it in `.claude/settings.local.json`) | `[mcp_servers.fallow]` in `.codex/config.toml` (applies once the project is trusted; the `codex mcp add` next step works immediately) | `mcpServers.fallow` in `.cursor/mcp.json` | `mcp.servers.fallow` (`type: "local"`, array `command`) in `opencode.json` (or `manual_command` when only `opencode.jsonc` exists so comments stay intact) | `mcpServers.fallow` in `.gemini/settings.json` | `mcpServers.fallow` in `.mcp.json` (shared with Claude Code; `~/.copilot/mcp-config.json` under `--user`) |
| `hooks` | `.claude/settings.json` PreToolUse gate plus `.claude/hooks/fallow-gate.sh` | `.codex/hooks.json` PreToolUse gate plus `.codex/hooks/fallow-gate.sh` (Codex runs it after you trust it in `/hooks`), and a marked routing block in `AGENTS.md` | `.cursor/hooks.json` beforeShellExecution gate plus `.cursor/hooks/fallow-gate.sh` | skipped (`unsupported_harness`) | skipped (`unsupported_harness`) | skipped (`unsupported_harness`) |

A new setup with the `hooks` step also gets one `guardrails` row for the project config. The step sets `audit.failOnBaselineGrowth: true` and `audit.failOnWeakening` to `threshold-lowered`, `suppression-added`, `security-check-removed`, `policy-relaxed` and `unique-constraint-removed`. The step also sets `minimumVersion`, because an older fallow rejects the new key. It creates `.fallowrc.json` when the project has no config. The commit gate and `fallow audit` in CI read these keys, so tell the user that both can fail. An existing setup keeps its config: the row is `skipped` with `existing_setup`, and `--guardrails` turns the gates on. `uninstall` keeps the keys, because CI can use them.

With `--user`, both Grok Build interfaces use only `~/.agents/skills/`. Uninstall keeps a shared skill while another harness uses it. Status reports local edits to a managed `SKILL.md` as `edited`. Review the edits before you use `--force` to replace or remove the skill.

The guide is a starter `AGENTS.md` with the task map when the file is absent. An existing `AGENTS.md` gets a marked block with the commit and push gate and a pointer to the `fallow` skill, which has the task map.

Install upgrades the files of an earlier version:

- **Unmodified guide:** when nobody edited the `AGENTS.md` that fallow wrote, install replaces it with the guide of the current version. The import blocks in the file stay. Until then, `fallow setup agent status` reports the guide as `stale`.
- **Edited guide:** install does not overwrite your text. It updates only the marked block. When your text has commands that v4 removed, the `next_actions` entry `update-agents-guide` lists the line numbers and names `fallow migrate v4`, which previews each replacement.
- **Skill files:** install deletes the files of a fallow-managed skill that the current version does not ship, for example `references/cli/dupes.md`. Your own files in the skill directory stay.

The step writes each released skill: `fallow` for analysis and `fallow-setup` for setting up code-quality tooling. Each skill is a small pointer to `node_modules/fallow/skills/<name>` when that copy exists (so it never drifts from the installed binary); otherwise the tree embedded in the binary is written. Each skill picks its source on its own, so an older npm package without `fallow-setup` still gets the embedded copy of that skill. The MCP command is probed before anything is written: `npx --no -- fallow-mcp` for an npm-installed project, `fallow-mcp` from `PATH`, or the running multicall binary when the file name in the written command is `fallow` (`fallow.exe` on Windows). A release asset under its download name, for example `fallow-linux-x64-gnu`, is not used as the launcher: rename it to `fallow` first. A user-level entry (`--user`) and the printed `codex mcp add` and `claude mcp add --scope user` commands never use `npx`, because a user-level server starts in every project: they use the absolute path of the first `fallow-mcp` on `PATH`, as found, that is outside the project and has no `node_modules` component, or of the running multicall binary under the same rule. `agent status` reports a user-level `npx` entry, a user-level gate script from an older fallow, and any managed MCP entry whose launcher cannot be resolved in the current shell as `stale` (for a project `npx` entry without `node_modules/.bin/fallow-mcp`, `status` notes that `npx` can start only a global npm install; `status` does not execute launchers, so a standalone `fallow` binary on `PATH` passes for `fallow mcp-server`). When no launcher exists the step is `skipped` with `mcp_entry_unavailable` rather than writing a config that cannot start.

Every file or block carries a `<!-- fallow:agent-install v1 ... -->` marker. Re-running is byte-stable. An existing skill named `fallow` or `fallow-setup` without a marker is `refused` (`skill_name_taken`) unless `--force`; the other skill is still written. JSON and TOML cannot carry a marker, so a `fallow` MCP entry counts as fallow-managed only when its command is one fallow writes; any other entry is `refused` (`mcp_entry_foreign`) and never removed without `--force`. `--force` on an unparsable config file saves the old bytes as `<file>.fallow-bak` before rewriting. When only `opencode.jsonc` exists without `opencode.json`, fallow leaves it untouched even with `--force` and prints the `opencode mcp add` command. `uninstall` removes managed content, deletes a config file it emptied (and an emptied `.cursor/`, `.codex/`, or `.gemini/` directory), and deletes `AGENTS.md`, `CLAUDE.md`, or `GEMINI.md` only while the file still matches what fallow authored. A selective `--harness` uninstall preserves shared `AGENTS.md`, `.agents/skills/`, and `.mcp.json` while another harness in the same scope still relies on them.

## Flags

| Flag | Applies to | Description |
|---|---|---|
| `--harness <auto\|claude\|codex\|grok\|opencode\|gemini\|copilot>` | `install`, `uninstall` | Repeat or separate values with commas; default `auto` |
| `--without <guide\|skill\|mcp\|hooks>` | `install` | Skip a step; repeatable |
| `--dry-run` | `install`, `uninstall` | Print the plan without touching the filesystem |
| `--force` | `install`, `uninstall` | Replace or remove skills, hook scripts, or config files fallow did not write |
| `--approve` | `install` | Pre-approve the project MCP server for yourself in `.claude/settings.local.json`; refused when that file is tracked by git, and skipped when `.mcp.json` has no fallow-managed `fallow` entry |
| `--user` | `install`, `uninstall` | Skill, MCP config, and gate under `$HOME` (`~/.claude/skills`, `~/.agents/skills`, `~/.codex/config.toml`, `~/.cursor/mcp.json`, `~/.config/opencode/opencode.json`, `~/.gemini/settings.json`, `~/.copilot/mcp-config.json`, `~/.claude/hooks`, `~/.codex/hooks.json`, `~/.cursor/hooks.json`); the guide step and the `AGENTS.md` routing block are skipped, and Claude Code prints the `claude mcp add --scope user` command instead of editing `~/.claude.json` |
| `--gitignore-claude` | `install` | Append `.claude/` to `.gitignore` |
| `--strict` | `install` | Write strict mode into the gate script: the gate blocks a git commit or push when it cannot run the audit. Commit the script to turn on strict mode for each user of the repository. A reinstall without `--strict` or `--no-strict` keeps the value of the script. With `--user`, strict mode applies to each repository that the user gate audits. Refused with `--without hooks` |
| `--no-strict` | `install` | Turn off the strict mode that `--strict` wrote into the gate script |
| `--local-only` | `install` | Write local-only mode into a project-scope gate script: run only the project's own fallow (`node_modules/.bin/fallow` or Yarn PnP) and block with exit 2 when it is missing instead of falling back to `PATH` or `npx`. Works with `--strict`. A reinstall without `--local-only` or `--no-local-only` keeps the value of the script. Refused with `--without hooks` or `--user` |
| `--no-local-only` | `install` | Turn off local-only mode in the gate script and allow falling back to `fallow` on `PATH` |
| `--guardrails` | `install` | Turn on `audit.failOnBaselineGrowth` and `audit.failOnWeakening` in the project config, also in an existing setup. Keeps a kinds list that the config already has. Refused with `--without hooks` or `--user` |
| `--no-guardrails` | `install` | Do not turn on the two gates in a new setup. Does not turn off a gate that the config already has. Refused with `--without hooks` or `--user` |

Root: the git toplevel of the current directory unless `--root` is passed explicitly, so a run from a monorepo package still writes where the harnesses read. The chosen root is the first line of output and `root` in JSON.

## Output

Human output groups paths under "Shared with your team (commit these)" and "Local to you". JSON:

```json
{
  "kind": "agent-install",
  "protocol_version": 1,
  "schema_version": 1,
  "type_aware": { "enabled": false, "version": null },
  "fallow_version": "4.3.0",
  "root": "/abs/path",
  "mode": "install",
  "dry_run": false,
  "harnesses": ["claude", "codex"],
  "detected": true,
  "evidence": [{"harness": "claude", "evidence": [".claude", "$CLAUDECODE"]}],
  "steps": [
    {"harness": null, "step": "guide", "status": "written", "scope": "shared", "path": "AGENTS.md"},
    {"harness": "claude", "step": "mcp", "status": "skipped", "scope": "local", "path": ".claude/settings.local.json", "reason": "approval_not_requested"}
  ],
  "next_actions": [{"id": "codex-mcp-add", "command": "codex mcp add fallow -- /usr/local/bin/fallow-mcp", "reason": "...", "mutating": true}],
  "exit_code": 0
}
```

`status` values: `written`, `removed`, `unchanged`, `skipped`, `refused`, `failed`. Under `--dry-run`, `dry_run` is `true` and `written` or `removed` report the projected outcome for each step without modifying files on disk. Exit code 2 when any step is `refused` or `failed`; every other step still runs. `kind` is `agent-install`, `agent-uninstall`, or `agent-status`; `protocol_version` is `1` and `schema_version` is `1`. `fallow setup agent status` reports `surfaces[]` with `installed`, `stale`, `edited`, `absent`, or `foreign`. It also reports `gates[]`: `gate` (`baseline_growth` or `guardrail_weakening`), `state` (`on`, `off` or `unknown`), `config_key` and an optional `detail`. When a gate is off, the `next_actions` entry `enable-guardrails` has the command that turns it on. `next_actions` is deliberately not `next_steps`: entries flagged `mutating: true` write harness config when run, unlike the read-only `next_steps[]` of the analysis commands.

## Examples

```bash
fallow setup agent install --dry-run                       # show the plan for the detected harnesses
fallow setup agent install                                 # wire everything detected
fallow setup agent install --harness claude --approve
fallow setup agent install --harness opencode,gemini,copilot
fallow setup agent install --without hooks --format json --quiet
fallow setup agent install --guardrails --dry-run          # preview the two gates in an existing setup
fallow setup agent status --format json
fallow setup agent uninstall --dry-run
```
