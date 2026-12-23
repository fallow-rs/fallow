# `config show`

`fallow config show` prints the configuration as JSON after Fallow merges `extends`. If Fallow finds no config file, it prints the defaults.

```bash
fallow config show                         # Print the configuration as JSON.
fallow config show --path                  # Print only the config file path.
fallow config show --files                 # each config file that Fallow loads, as JSON
fallow config show --resolved --for audit   # each decision of an audit run and its cause
```

`--resolved` prints the decisions of a run as JSON: for each analysis whether it runs and its production mode, and the run settings, each with its source (a flag, an environment variable by name, a config key with its file, or a default). `--for` picks the command whose rules apply (`combined`, `audit`, `dead-code`, `duplication`, `health`); the default is the bare run. A config that does not resolve exits 2 with a structured error.

`--files` prints the config file and each `extends` target as JSON with `kind: "config-files"`. Each entry of `files` has a `type`. A `file` has the absolute `path` as the config names it, each symbolic link of that path in `links`, and the real file in `target`. A `package` and a `url` have the entry in `source`. A package in the project, for example a workspace package, also has a `file` entry for its config and for the `package.json` that selects it. `absent` has each path where Fallow looked first and found no file, so a new file there changes the config. Without a config file, `files` is empty and the exit code is 0. A config that does not load exits 2 with a structured error.

## Flags

<!-- generated:flags:config:start -->
| Flag | Type | Default | Description |
|---|---|---|---|
| `--path` | `bool` | `false` | Print only the config file path (one line, no JSON) |
| `--files` | `bool` | `false` | Print the config file and each `extends` target that Fallow loads as JSON. A local file has its path, each symbolic link of that path and the file behind the links. The output also has each path where Fallow looked first and found no file. The command does not start an analysis |
| `--resolved` | `bool` | `false` | Print each decision of a run and its source as JSON, including the selected analyses, production modes, `settings.type_aware_require` and `settings.type_aware_projects`. Environment variables show by name only. Invalid type-aware settings that the run reads cause exit code 2 |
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
