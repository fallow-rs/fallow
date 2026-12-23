# `config show`

`fallow config show` prints the configuration as JSON after Fallow merges `extends`. If Fallow finds no config file, it prints the defaults.

```bash
fallow config show                         # Print the configuration as JSON.
fallow config show --path                  # Print only the config file path.
fallow config show --resolved --for audit   # each decision of an audit run and its cause
```

`--resolved` prints the decisions of a run as JSON: for each analysis whether it runs and its production mode, and the run settings, each with its source (a flag, an environment variable by name, a config key with its file, or a default). `--for` picks the command whose rules apply (`combined`, `audit`, `dead-code`, `duplication`, `health`); the default is the bare run. A config that does not resolve exits 2 with a structured error.

`rules` in the `--resolved` output has an entry for each rule code. The severity of a run can differ from the config, because type-aware analysis and production mode change some rules:

- `severity` is the severity in the run that `--for` names, with the flags and environment variables of this call. A matching `overrides` entry can change it for a file.
- `configured_severity` is the severity that `fallow config show` prints.
- `confirmed_severity` is present when a finding can get another severity than `severity`. A finding gets it only when type-aware analysis confirms the finding. For example, an `unused-class-member` finding is `warn` and can become `error`.
- `reason` is present when a finding can have another severity than the configured one: `type-aware`, `production` (the rule does not run in production mode) or `requires-production` (the rule runs only in production mode).

When type-aware analysis is on but Fallow finds no companion, the run lowers `error` to `warn` for `unused-export`, `unused-type`, `unused-class-member`, `test-only-export` and `private-type-leak`. The output does not include this change, because `config show` does not start the companion.

`fallow config show` without `--resolved` prints a one-line note on stderr when type-aware analysis or production mode in the config can change a severity. `--quiet` hides the note.

## Flags

<!-- generated:flags:config:start -->
| Flag | Type | Default | Description |
|---|---|---|---|
| `--path` | `bool` | `false` | Print only the config file path (one line, no JSON) |
| `--resolved` | `bool` | `false` | Print each decision of a run and its source as JSON, including the selected analyses, production modes, the severity of each rule, `settings.type_aware_require` and `settings.type_aware_projects`. Environment variables show by name only. Invalid type-aware settings that the run reads cause exit code 2 |
| `--for` | `combined\|audit\|dead-code\|duplication\|health` | - | The command whose rules `--resolved` applies. Without it, the rules of the bare `fallow` run apply |
| `--only-analyses` | `dead-code\|duplication\|health\|architecture` | - | With `--resolved`: run only these analyses, as `--only-analyses` of the bare run or of `fallow audit` does |
| `--skip-analyses` | `dead-code\|duplication\|health\|architecture` | - | With `--resolved`: skip these analyses, as `--skip-analyses` of the bare run or of `fallow audit` does |
| `--production-dead-code` | `bool` | `false` | With `--resolved`: run dead-code analysis in production mode |
| `--production-health` | `bool` | `false` | With `--resolved`: run health analysis in production mode |
| `--production-duplication` | `bool` | `false` | With `--resolved`: run duplication analysis in production mode |

Common global flags for this command: [`--format`](global-flags.md), [`--quiet`](global-flags.md), [`--config`](global-flags.md), [`--root`](global-flags.md).
<!-- generated:flags:config:end -->
## Exit Codes

| Code | Meaning |
|------|---------|
| `0` | Fallow printed the requested output. Without a config file, `config show` uses the defaults. |
| `2` | Fallow could not load the configuration. Check the syntax and any explicit `--config` path. |
| `3` | `config show --path` found no config file. |

Honors the global `--config <path>` flag: if passed, that path is loaded directly instead of walking the directory tree.

The `loaded config: <path>` line is also emitted to stderr automatically at the start of every human-format CLI run (suppressed by `--quiet` and non-human formats).
