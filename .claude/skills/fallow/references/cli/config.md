# `config show`

`fallow config show` prints the configuration as JSON after Fallow merges `extends`. If Fallow finds no config file, it prints the defaults.

```bash
fallow config show                         # Print the configuration as JSON.
fallow config show --path                  # Print only the config file path.
fallow config show --resolved --for audit   # each decision of an audit run and its cause
```

`--resolved` prints the decisions of a run as JSON: for each analysis whether it runs and its production mode, and the run settings, each with its source (a flag, an environment variable by name, a config key with its file, or a default). `--for` picks the command whose rules apply (`combined`, `audit`, `dead-code`, `duplication`, `health`); the default is the bare run. A config that does not resolve exits 2 with a structured error.

`rules` in the `--resolved` output has an entry for each rule code that has a severity in a run, and for `introduced-clone-group`. The severity of a run can differ from the config:

- `severity` is the severity in the run that `--for` names, with the flags and environment variables of this call. It is `off` when the rule reports nothing in this run. For `introduced-clone-group`, `off` means that clone groups do not affect the audit verdict: the audit still lists them. A matching `overrides` entry can change it for a file.
- `configured_severity` is the severity of the config file, or the default of the rule. A security rule that the config does not set shows `off`, because only `fallow security` has a default for it.
- `reason` is present when the two severities differ.
- `exceptions` lists the findings that can get another severity. Each entry has `when` and `severity`.

| `reason` | Meaning |
|---|---|
| `type-aware` | Type-aware analysis turns the rule on, because the config does not set it |
| `production` | The rule does not run in production mode |
| `requires-production` | The rule runs only in production mode |
| `not-configured` | The config has no setting that lets the rule report, for example `long-file` without `health.maxFileLines` |
| `not-in-run` | The command and its selected analyses do not report the rule. For example, `fallow dead-code` reports no architecture rule, and only `fallow security` reports a security rule |
| `introduced-clone-group` | `fallow audit` uses the severity of `introduced-clone-group` instead of `code-duplication` |

| `when` | Findings that get the severity of the entry |
|---|---|
| `type-aware-confirmed` | Type-aware analysis confirms the finding. An `unused-class-member` finding is `warn` and can become `error` |
| `no-type-aware-companion` | All findings of the rule, when type-aware analysis is on and the run finds no companion |
| `banned-dependency` | A `policy-violation` finding of a `bannedDependencies` entry. The default of an entry is `error`, also when the rule is `warn` |
| `rule-pack-severity` | A `policy-violation` finding of a rule pack rule that sets this severity |
| `stricter-base-config` | A `weakened-test` finding for a config change that weakens the rule. The entry has no `severity`, because the base config gives it |
| `test-file` | A complexity finding in a test file, unless `audit.gateTestFiles` is on |
| `estimated-coverage` | A `high-crap-score` finding with estimated coverage and no other exceeded limit, with the `new-only` gate |

A later version can add values to `reason` and `when`. Flags of the analysis command that `config show` does not accept, such as `--fail-on-findings`, `--gate` or `--css`, can also change a severity or turn on a rule.

`fallow config show` without `--resolved` prints a one-line note on stderr when a run with only this config can use another severity for a rule. The note reads no environment variables. `--quiet` hides the note.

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
