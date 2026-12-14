# `migrate`: Config Migration

Migrates configuration from knip and/or jscpd to fallow. Auto-detects config files.

## Flags

<!-- generated:flags:migrate:start -->
| Flag | Type | Default | Description |
|---|---|---|---|
| `--toml` | `bool` | `false` | Generate `fallow.toml` instead of JSONC |
| `--jsonc` | `bool` | `false` | Write `.fallowrc.jsonc` instead of `.fallowrc.json`. Both contain the same JSONC with comments, while `.jsonc` helps editors enable comment highlighting. By default, Fallow mirrors the source extension (`knip.jsonc` writes `.fallowrc.jsonc`; `knip.json` writes `.fallowrc.json`) |
| `--dry-run` | `bool` | `false` | Preview the generated config file without writing it |
| `--from` | `string` | - | Source config or saved baseline. Baseline conversion prints JSON to stdout |

Common global flags for this command: [`--root`](global-flags.md), [`--config`](global-flags.md).
<!-- generated:flags:migrate:end -->
Without `--jsonc` or `--toml`, fallow auto-mirrors the source extension: a `knip.jsonc` migration writes `.fallowrc.jsonc`, a `knip.json` migration writes `.fallowrc.json`.

## Detected Source Configs

- `knip.json`, `knip.jsonc`, `.knip.json`, `.knip.jsonc`
- `package.json` embedded `knip` field
- `.jscpd.json`
- `package.json` embedded `jscpd` field

## Examples

```bash
fallow migrate --dry-run        # preview
fallow migrate                  # auto-detect; mirrors source extension
fallow migrate --jsonc          # force .fallowrc.jsonc output
fallow migrate --toml           # output as fallow.toml
fallow migrate --from knip.jsonc
```
