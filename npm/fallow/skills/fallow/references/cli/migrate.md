# `migrate`: Config Migration

Use `fallow migrate` to import a knip, jscpd, or stylelint config.
Use `fallow migrate v4` to upgrade a Fallow project.

## Upgrade to v4

Run `fallow migrate v4 --dry-run --preserve-v3-defaults` on the source
revision that produced the baselines. Use `--config <path>` to select a
project config. Without `--write`, the command only shows a diff. Use
`--format json` for the file paths, diffs, and notes.

Review rule suggestions, duplicate settings, and each baseline path.
A path under `baselines` also applies outside `audit`. The defaults flag
sets implicit rule severities and `security.candidates` to their v3 values and
leaves explicit rules in place. Omit it to use the v4 defaults for implicit
rules and security detection.

After approval, repeat the preview command with `--write` in place of
`--dry-run`. Read the new files with v3.59 or v4. For an embedded regression
baseline, pass `--regression-baseline fallow-regression.json` with
`--fail-on-regression`.

A short clone key must match one group in the source files. A health
baseline with counts alone needs a new v3 baseline. On the original
revision, run `fallow health --baseline-mode identity --save-baseline <path>`
before the upgrade.

## Flags

<!-- generated:flags:migrate:start -->
| Flag | Type | Default | Description |
|---|---|---|---|
| `--toml` | `bool` | `false` | Generate `fallow.toml` instead of JSONC |
| `--jsonc` | `bool` | `false` | Write `.fallowrc.jsonc` instead of `.fallowrc.json`. Both contain the same JSONC with comments, while `.jsonc` helps editors enable comment highlighting. By default, Fallow mirrors the source extension (`knip.jsonc` writes `.fallowrc.jsonc`; `knip.json` writes `.fallowrc.json`) |
| `--dry-run` | `bool` | `false` | Preview the generated config file without writing it |
| `--from` | `string` | - | Path to the source config file (auto-detected if omitted) |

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
