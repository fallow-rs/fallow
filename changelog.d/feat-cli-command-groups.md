### Changed

- **Use the new command paths in v4.** Run `fallow migrate v4` to preview changes to scripts and CI files. Review the manual replacements before you apply the changes. Old paths exit with code 2 and show a replacement. The installed gate still uses `fallow hooks gate-runtime`.

| v3 command after `fallow` | v4 command after `fallow` |
| --- | --- |
| `dupes` | `duplication` |
| `check` | `dead-code` |
| `review` | `audit --brief` |
| `setup-hooks` | `setup hooks install --target agent` or `setup agent install` |
| `config-schema` | `schema config` |
| `plugin-schema` | `schema plugin` |
| `rule-pack-schema` | `schema rule-pack` |
| `trace-error` | `trace error` |
| `audit-cache status` | `config cache status` |
| `audit-cache prune` | `config cache prune` |
| `audit-cache remove` | `config cache clear` |
| `hooks` | `setup hooks` |
| `agent` | `setup agent` |
| `ci-template` | `setup ci-template` |
| `recommend` | `setup recommend` |
| `type-aware` | `setup type-aware` |
| `plugin-check` | `config plugins` |
| `rule-pack` | `config rule-pack` |
| `baselines` | `config baselines` |
| `config` | `config show` |
| `list --boundaries` | `project boundaries` |
| `list --workspaces` | `project workspaces` |
| `list` | `project info` |
| `workspaces` | `project workspaces` |
| `suppressions` | `project suppressions` |
| `impact` | `project impact` |
| `decision-surface` | `audit --decisions` |
