# Architecture overview

This page gives the system design and lists the external interfaces of Fallow.
Use it as the entry point, then follow the links for detail.

## Design

Fallow is a Rust analyzer for JavaScript and TypeScript.
It parses source with Oxc and does not use the TypeScript compiler.
The analysis pipeline has these stages:

```text
config -> discovery -> extract -> resolve -> graph -> analyze -> output
```

- [Repository map](development/repo-map.md): crate ownership and hotspots.
- [Architecture invariants](architecture-invariants.md): crate boundaries and dependency direction.
- [Detection internals](reference/detection-internals.md): extraction, graph and analysis behavior.

## External interfaces

| Interface | Direction | Contract |
| --- | --- | --- |
| CLI (`fallow`) | User and CI to Fallow | Commands, flags and exit codes: `0` success, `1` error-severity findings, `2` invalid input or execution error. |
| Config files | User to Fallow | Validated by `schema.json`. |
| Plugin files | User to Fallow | Validated by `plugin-schema.json` and `rule-pack-schema.json`. See [plugin authoring](plugin-authoring.md). |
| JSON, SARIF, CodeClimate, compact, markdown and badge output | Fallow to CI and tools | Typed output contract. See [output schema](output-schema.json). |
| LSP server (`fallow-lsp`) | Editor to Fallow | Diagnostics, code actions, code lens and hover. See [LSP internals](reference/lsp-internals.md). |
| MCP server (`fallow-mcp`) | Agent to Fallow | Tools over the shared analysis. See [MCP internals](reference/mcp-internals.md). |
| Node.js bindings | Node.js to Fallow | `crates/napi` calls `fallow_engine::programmatic` and the companion clients. |
| `fallow` npm package | Registry to user | Wrapper package with per-platform binary packages. |
| GitHub Action and GitLab CI template | CI to Fallow | `action.yml`, `action/` and `ci/`. |
| VS Code extension | Editor to Fallow | `editors/vscode`, a client of the LSP server. |

Output formats, the config schema and exit codes are public contracts.
[Backwards compatibility](backwards-compatibility.md) states the rules for changing them.

## Trust boundaries

[SECURITY.md](../SECURITY.md) describes the threat model, the build-time trust boundary and the release signing path.

### Git process protections

`git_command` in `crates/engine/src/git_env.rs` builds each Git process of the engine.
It stops the programs that the config of a repository names.
The config probe lists the config keys, and the command line overrides each filter driver and config hook.
Each Git version reads `-c`, so these overrides do not depend on `GIT_CONFIG_COUNT` (Git 2.31).

Git fails before the subcommand in three cases:

- The config exceeds a limit of the probe.
- A filter driver or config hook has `=` in its name, and Git is older than 2.31. The override then needs `--config-env` (Git 2.31).
- A filter driver or config hook has an uppercase letter in its name, and Git is older than 2.12.2. That Git changes the key of `-c` to lowercase.

Git ignores a setting that it does not know. This table lists the settings that need a newer Git:

| Setting | First Git version | Effect on an older Git |
| --- | --- | --- |
| `safe.bareRepository=explicit` | 2.38 | No protection. Git uses a bare repository that it finds on its own. |
| `GIT_NO_LAZY_FETCH=1` | 2.45, and 2.39.4, 2.40.2, 2.41.1, 2.42.2, 2.43.4 and 2.44.1 | Git starts a lazy fetch. `GIT_ALLOW_PROTOCOL=none` stops that fetch before it runs a transport program. |
| `core.fsmonitor=false` as a boolean | 2.36 | Git runs the command `false`, not the program of the repository. |
| `hook.<name>.enabled=false` | 2.54 | Not necessary. An older Git has no config hooks. |
| `git config --show-scope` in the probe | 2.26 | A second probe runs without the option. Fallow then refuses each explicit fetch. |
| `git config --show-origin` in the probe | 2.8 | No protection from filter drivers, because the probe fails. |
