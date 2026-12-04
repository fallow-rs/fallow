# `init`: Config Generation

Creates a config file in the project root.

## Flags

<!-- generated:flags:init:start -->
| Flag | Type | Default | Description |
|---|---|---|---|
| `--toml` | `bool` | `false` | Generate `fallow.toml` instead of JSONC |
| `--agents` | `bool` | `false` | Create a starter `AGENTS.md` guide for coding agents. Fills in only the commands that fallow can read from the project, and leaves the other lines blank. Does not overwrite an existing `AGENTS.md`. |
| `--hooks` | `bool` | `false` | Install a Git pre-commit hook in `.git/hooks/` that runs fallow on changed files. Alias for `fallow hooks install --target git` |
| `--branch` | `string` | - | Deprecated no-op. The pre-commit hook always runs `fallow audit --staged` against `HEAD` |
| `--decline` | `bool` | `false` | Record that this project intentionally stays without a config file, suppressing setup prompts. Writes no config file and is idempotent |

Common global flags for this command: [`--root`](global-flags.md), [`--config`](global-flags.md).
<!-- generated:flags:init:end -->
## Examples

```bash
fallow init              # creates .fallowrc.json with $schema
fallow init --toml       # creates fallow.toml
fallow init --agents     # scaffolds a starter AGENTS.md prefilled from detected project info (never overwrites)
fallow hooks install --target git   # pre-commit hook: fallow audit --staged
```
